//! Text-only cuts of an ordinary local conversation. Keep outbound delivery,
//! permissions, execution state and audit decisions out of copied paths.
//! The active transcript and alternatives share one atomic store update.
use super::chat_reads::projected_messages;
use super::local_chat::{check_agent, install};
use super::*;

const BRANCH_LIMIT: usize = 8;
const RETAINED_BYTES: usize = 1_048_576;
type PathEvents = Vec<SessionHistoryEvent>;
type Outcome<T> = Result<T, RpcDispatchOutcome>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    session_key: String,
    agent_id: Option<String>,
    entry_id: Option<String>,
    leaf_entry_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation<'a> {
    List,
    Fork(&'a str),
    Rewind(&'a str),
    Switch(&'a str),
}

fn invalid(message: &str) -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request(message.to_owned())
}

impl Input {
    fn operation(&self, method: &str) -> Outcome<Operation<'_>> {
        let id = |value: &str| {
            !value.trim().is_empty() && !value.chars().any(char::is_control) && value.len() <= 1024
        };
        match (
            normalize(method).as_str(),
            self.entry_id.as_deref(),
            self.leaf_entry_id.as_deref(),
        ) {
            ("sessions.branches.list", None, None) => Ok(Operation::List),
            ("sessions.branches.switch", None, Some(value)) if id(value) => {
                Ok(Operation::Switch(value.trim()))
            }
            ("sessions.fork", Some(value), None) if id(value) => Ok(Operation::Fork(value.trim())),
            ("sessions.rewind", Some(value), None) if id(value) => {
                Ok(Operation::Rewind(value.trim()))
            }
            _ => Err(invalid("expected appropriate message or branch ID")),
        }
    }
}

pub(super) fn ordinary_message(event: &SessionHistoryEvent) -> bool {
    event.kind == SessionHistoryKind::Send
        && matches!(
            event.source.as_deref(),
            Some("chat" | "chat.inject" | "chat.local" | "agent.assistant.local")
        )
        && event.channel.as_deref().is_none_or(|s| s == "webchat")
        && event.to.is_none()
        && event.thread_id.is_none()
        && event.account_id.is_none()
        && event.command.is_none()
        && event.action.is_none()
        && event.risk_score.is_none()
        && event.reply_back.is_none()
        && event.text.as_deref().is_some_and(|t| {
            !t.trim().is_empty() && t != "[attachment]" && t.chars().count() <= 12_000
        })
}

fn project(events: &[SessionHistoryEvent]) -> Outcome<Vec<Value>> {
    if events.len() > MAX_SESSION_HISTORY_PER_SESSION || !events.iter().all(ordinary_message) {
        return Err(invalid("only local text chat supports branching"));
    }
    let projected = projected_messages(events.iter().cloned(), 12_000);
    if projected.len() != events.len() {
        return Err(invalid("unsupported message on local path"));
    }
    Ok(projected)
}

fn leaf(messages: &[Value]) -> Option<&str> {
    messages.last().and_then(|message| message["id"].as_str())
}

fn branches(current: &[Value], others: &[Vec<Value>]) -> Outcome<Value> {
    let mut tips = HashSet::new();
    let mut views = Vec::new();
    for (i, path) in std::iter::once(current)
        .chain(others.iter().map(Vec::as_slice))
        .enumerate()
    {
        let Some(tip) = leaf(path) else { continue };
        if !tips.insert(tip) {
            return Err(invalid("ambiguous branch tips; refusing mutation"));
        }
        let headline = path
            .iter()
            .rev()
            .find(|m| m["role"] == "user")
            .and_then(|m| m["content"].as_str())
            .unwrap_or("");
        views.push(json!({
            "leafEntryId":tip, "headline":truncate_text(headline,120),
            "messageCount":path.len(),"active":i==0
        }));
    }
    Ok(json!({"branches":views}))
}

fn retained_size(paths: &[PathEvents]) -> Outcome<()> {
    if paths.len() > BRANCH_LIMIT {
        return Err(invalid("retained branch limit reached"));
    }
    let mut budget = RETAINED_BYTES;
    for path in paths {
        let size = serde_json::to_vec(path)
            .map_err(|_| RpcDispatchOutcome::internal_error("cannot encode branch"))?
            .len();
        budget = budget
            .checked_sub(size)
            .ok_or_else(|| invalid("retained branches exceed storage budget"))?;
    }
    Ok(())
}

fn fork_entry(prefix: &[SessionHistoryEvent]) -> Outcome<SessionEntry> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| RpcDispatchOutcome::internal_error("cannot allocate session key"))?;
    let key = format!(
        "agent:main:webchat:dm:{}",
        BASE64_URL_SAFE_NO_PAD.encode(bytes)
    );
    let mut entry = SessionEntry::new(&key);
    entry.history.extend(prefix.iter().cloned());
    Ok(entry)
}

fn plan(mut row: SessionEntry, operation: Operation<'_>) -> Outcome<(Value, Option<SessionEntry>)> {
    let active: PathEvents = row
        .history
        .iter()
        .filter(|e| e.kind == SessionHistoryKind::Send)
        .cloned()
        .collect();
    let projected = project(&active)?;
    retained_size(&row.alternate_paths)?;
    let alternatives = row
        .alternate_paths
        .iter()
        .map(|events| project(events))
        .collect::<Outcome<Vec<_>>>()?;
    let views = branches(&projected, &alternatives)?;
    let mut answer = json!({});
    let next = match operation {
        Operation::List => return Ok((views, None)),
        Operation::Switch(id) => {
            if Some(id) == leaf(&projected) {
                return Err(invalid("branch is already active"));
            }
            let index = alternatives
                .iter()
                .position(|p| leaf(p) == Some(id))
                .ok_or_else(|| invalid("not an available branch tip"))?;
            row.alternate_paths.remove(index)
        }
        Operation::Rewind(id) | Operation::Fork(id) => {
            let index = projected
                .iter()
                .position(|message| message["id"] == id)
                .ok_or_else(|| invalid("message not on the active path"))?;
            if projected[index]["role"] != "user" {
                return Err(invalid("entry is not a user message"));
            }
            answer["editorText"] = json!(active[index].text);
            if matches!(operation, Operation::Fork(_)) {
                let entry = fork_entry(&active[..index])?;
                answer["sessionKey"] = json!(entry.key);
                return Ok((answer, Some(entry)));
            }
            active[..index].to_vec()
        }
    };
    // A rewind can leave the cursor at a shared ancestor. Do not manufacture
    // another retained leaf for an unedited prefix of an existing branch.
    let next_messages = project(&next)?;
    if !projected.is_empty()
        && !alternatives
            .iter()
            .any(|prior| prior.starts_with(&projected))
    {
        row.alternate_paths.push(active);
    }
    let archived = row
        .alternate_paths
        .iter()
        .map(|path| project(path))
        .collect::<Outcome<Vec<_>>>()?;
    branches(&next_messages, &archived)?;
    retained_size(&row.alternate_paths)?;
    let decisions = row
        .history
        .iter()
        .filter(|e| e.kind != SessionHistoryKind::Send)
        .count();
    if decisions + next.len() > MAX_SESSION_HISTORY_PER_SESSION {
        return Err(invalid("cannot switch without evicting audit events"));
    }
    // Timestamps can tie or move backwards. Preserve the order of sends
    // and of audit decisions independently of the host's wall clock.
    let mut incoming = next.into_iter();
    row.history = std::mem::take(&mut row.history)
        .into_iter()
        .filter_map(|event| {
            if event.kind == SessionHistoryKind::Send {
                incoming.next()
            } else {
                Some(event)
            }
        })
        .collect();
    row.history.extend(incoming);
    row.updated_at_ms = now_ms();
    Ok((answer, Some(row)))
}

impl RpcDispatcher {
    pub(super) async fn handle_session_branch(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        match self.session_branch(req).await {
            Ok(answer) => RpcDispatchOutcome::Handled(answer),
            Err(error) => error,
        }
    }

    async fn session_branch(&self, req: &RpcRequestFrame) -> Outcome<Value> {
        let input: Input = self.session_params(req).await?;
        let op = input.operation(&req.method)?;
        let key = check_agent(&input.session_key, input.agent_id.as_deref()).map_err(invalid)?;
        let mutation = op != Operation::List;
        // Legacy agent runs do not carry the session key, so no cuts while
        // one is executing. Keep run admission serialized through persistence.
        let agent = self.agent_runs.state.lock().await;
        let chat = self.chat.state.lock().await;
        if mutation
            && (agent.entries.values().any(|e| e.status == "in_flight")
                || chat
                    .runs_by_id
                    .values()
                    .any(|r| r.session_key == key && r.status == ChatRunStatus::InFlight))
        {
            return Err(invalid("cannot change an active conversation"));
        }
        let runtime = self.sessions.runtime.lock().await;
        let mut entries = self.sessions.entries.lock().await;
        let Some(row) = entries.get(&key) else {
            // Opening a branch menu on an admitted, not-yet-created chat
            // is a pure read. A missing target still cannot be mutated.
            return match op {
                Operation::List => Ok(json!({"branches":[]})),
                _ => Err(invalid("unknown session")),
            };
        };
        let (answer, update) = plan(row.clone(), op)?;
        if let Some(entry) = update {
            if matches!(op, Operation::Fork(_)) && entries.contains_key(&entry.key) {
                return Err(RpcDispatchOutcome::internal_error("session key collision"));
            }
            install(&runtime, &mut entries, entry).map_err(RpcDispatchOutcome::internal_error)?;
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request, send};
    use super::super::tests::patch_config;
    use super::*;

    const KEY: &str = "agent:main:main";
    const LIST: &str = "sessions.branches.list";
    const SWITCH: &str = "sessions.branches.switch";
    const REWIND: &str = "sessions.rewind";
    const FORK: &str = "sessions.fork";

    async fn seed(rpc: &RpcDispatcher) {
        send(rpc, KEY, "u1", "First question", "chat.local").await;
        send(rpc, KEY, "a1", "First answer", "agent.assistant.local").await;
        send(rpc, KEY, "u2", "Second question", "chat.local").await;
        send(rpc, KEY, "a2", "Second answer", "agent.assistant.local").await;
    }

    async fn invalid(rpc: &RpcDispatcher, name: &str, params: Value) {
        assert!(
            matches!(
                request(rpc, name, params).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ),
            "{name} should fail"
        );
    }

    #[tokio::test]
    async fn fresh_branch_menu_is_empty_but_missing_targets_cannot_be_cut() {
        let rpc = RpcDispatcher::new();
        let key = "agent:main:session:fresh-chat";
        let labels = [
            json!({"sessionKey":key}),
            json!({"sessionKey":key,"agentId":"main"}),
        ];
        let mut cases = Vec::new();
        for params in labels {
            let result = read(&rpc, LIST, params.clone()).await;
            assert_eq!(result, json!({"branches":[]}));
            cases.push(json!([params, result]));
        }
        for args in [
            json!({"sessionKey":key,"agentId":"other"}),
            json!({"sessionKey":key,"entryId":"u1"}),
            json!({"sessionKey":key,"agentId":null}),
            json!({"sessionKey":"cron:other"}),
        ] {
            invalid(&rpc, LIST, args).await;
        }
        for action in [REWIND, FORK] {
            invalid(&rpc, action, json!({"sessionKey":key,"entryId":"u1"})).await;
        }
        invalid(&rpc, SWITCH, json!({"sessionKey":key,"leafEntryId":"a1"})).await;
        assert!(!rpc.sessions.entries.lock().await.contains_key(key));
        println!("branch-menu-fixture:{}", json!(cases));
    }

    #[tokio::test]
    async fn user_message_cut_fork_and_switch_roundtrip() {
        let rpc = RpcDispatcher::new();
        seed(&rpc).await;
        let cut = json!({"sessionKey":"main","entryId":"u2"});
        let before = read(&rpc, "sessions.get", json!({"key":"main"})).await;
        {
            let mut rows = rpc.sessions.entries.lock().await;
            let entry = rows.get_mut(KEY).unwrap();
            entry.exec_node = Some("never-inherit".into());
            entry.label = Some("unique".into());
            let mut audit = entry.history[1].clone();
            audit.kind = SessionHistoryKind::Decision;
            audit.text = None;
            audit.command = Some("audit".into());
            entry.history.push_back(audit);
        }
        let fork = read(&rpc, FORK, cut.clone()).await;
        assert_eq!(fork["editorText"], "Second question");
        let dst = fork["sessionKey"].as_str().unwrap();
        assert_ne!(dst, KEY);
        {
            let rows = rpc.sessions.entries.lock().await;
            let entry = &rows[dst];
            assert!(entry.label.is_none() && entry.exec_node.is_none());
            assert_eq!(entry.history.len(), 2);
            assert_ne!(entry.session_id, rows[KEY].session_id);
        }
        assert_eq!(
            read(&rpc, "sessions.get", json!({"key":"main"})).await,
            before
        );
        let rewind = read(&rpc, REWIND, cut.clone()).await;
        assert_eq!(rewind["editorText"], "Second question");
        invalid(&rpc, FORK, cut).await;
        send(&rpc, KEY, "new", "Different second question", "chat.local").await;
        let list = read(&rpc, LIST, json!({"sessionKey":KEY})).await;
        assert_eq!(list["branches"].as_array().unwrap().len(), 2);
        assert_eq!(list["branches"][0]["leafEntryId"], "new");
        assert_eq!(list["branches"][0]["active"], true);
        assert_eq!(list["branches"][1]["messageCount"], 4);
        let switch = read(
            &rpc,
            SWITCH,
            json!({"sessionKey":"main","leafEntryId":"a2"}),
        )
        .await;
        assert_eq!(
            read(&rpc, "sessions.get", json!({"key":"main"})).await,
            before
        );
        assert_eq!(
            rpc.sessions.entries.lock().await[KEY]
                .history
                .iter()
                .filter(|e| e.kind == SessionHistoryKind::Decision)
                .count(),
            1
        );
        let other = read(
            &rpc,
            SWITCH,
            json!({"sessionKey":"main","leafEntryId":"new"}),
        )
        .await;
        assert_eq!(other, json!({}));
        let live = read(&rpc, "sessions.get", json!({"key":KEY})).await;
        assert_eq!(live["messages"][2]["id"], "new");
        assert!(!live.to_string().contains("Second answer"));
        println!("branch-fixture:{}", json!([fork, rewind, list, switch]));
    }

    #[tokio::test]
    async fn reject_invalid_tips_crossovers_delivery_and_running_agents() {
        let rpc = RpcDispatcher::new();
        seed(&rpc).await;
        let cut = json!({"sessionKey":"main","entryId":"u1"});
        for args in [
            json!({"sessionKey":"main","entryId":"a1"}),
            json!({"sessionKey":"main","entryId":"u1","cwd":"."}),
            json!({"sessionKey":"main","entryId":"u1","agentId":"other"}),
            json!({"sessionKey":"main","entryId":"u1","agentId":null}),
            json!({"sessionKey":"cron:other","entryId":"u1"}),
            json!({"sessionKey":"main","entryId":"unknown"}),
            json!({"sessionKey":"main","leafEntryId":"a2"}),
            json!({"sessionKey":"main","entryId":"u1","leafEntryId":"a2"}),
        ] {
            invalid(&rpc, FORK, args.clone()).await;
            invalid(&rpc, REWIND, args).await;
        }
        invalid(
            &rpc,
            SWITCH,
            json!({"sessionKey":"main","leafEntryId":"a2"}),
        )
        .await;
        invalid(
            &rpc,
            SWITCH,
            json!({"sessionKey":"main","leafEntryId":"a1"}),
        )
        .await;
        invalid(&rpc, LIST, cut.clone()).await;
        rpc.agent_runs.start_run("pending").await;
        invalid(&rpc, REWIND, cut.clone()).await;
        rpc.agent_runs.complete_ok("pending".into()).await;
        assert_eq!(rpc.sessions.entries.lock().await.len(), 1);
        assert_eq!(
            read(&rpc, REWIND, cut.clone()).await["editorText"],
            "First question"
        );
        assert_eq!(
            read(&rpc, "sessions.get", json!({"key":"main"})).await["messages"],
            json!([])
        );
        read(
            &rpc,
            SWITCH,
            json!({"sessionKey":"main","leafEntryId":"a2"}),
        )
        .await;
        send(&rpc, KEY, "other", "not eligible", "send").await;
        invalid(&rpc, FORK, cut).await;
    }

    #[tokio::test]
    async fn archived_tips_persist_but_do_not_survive_reset_or_compaction() {
        let root = std::env::temp_dir().join(format!("local-cuts-{}", next_session_id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("sessions.json");
        let cfg = json!({"session":{"storePath":path}});
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, cfg.clone()).await;
        read(&rpc, "sessions.create", json!({"key":"main"})).await;
        seed(&rpc).await;
        let cut = json!({"sessionKey":"main","entryId":"u2"});
        read(&rpc, REWIND, cut.clone()).await;
        let fresh = RpcDispatcher::new();
        patch_config(&fresh, cfg.clone()).await;
        let switch = json!({"sessionKey":"main","leafEntryId":"a2"});
        read(&fresh, SWITCH, switch.clone()).await;
        read(&fresh, REWIND, cut).await;
        assert!(
            fresh
                .sessions
                .compact(KEY, 1)
                .await
                .expect("existing session")
                .compacted
        );
        invalid(&fresh, SWITCH, switch.clone()).await;
        send(&fresh, KEY, "next", "Newer", "chat.local").await;
        read(
            &fresh,
            REWIND,
            json!({"sessionKey":"main","entryId":"next"}),
        )
        .await;
        assert_eq!(
            fresh.sessions.entries.lock().await[KEY]
                .alternate_paths
                .len(),
            1
        );
        fresh.sessions.reset(KEY, "reset".into()).await;
        let reopened = RpcDispatcher::new();
        patch_config(&reopened, cfg).await;
        assert_eq!(
            read(&reopened, LIST, json!({"sessionKey":KEY})).await,
            json!({"branches":[]})
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn overflow_keeps_all_existing_paths_and_active_leaf() {
        let rpc = RpcDispatcher::new();
        for i in 0..=BRANCH_LIMIT {
            let id = format!("row-{i}");
            send(&rpc, KEY, &id, "A", "chat.local").await;
            let args = json!({"sessionKey":KEY,"entryId":id});
            if i == BRANCH_LIMIT {
                invalid(&rpc, REWIND, args).await;
            } else {
                read(&rpc, REWIND, args).await;
            }
        }
        let rows = rpc.sessions.entries.lock().await;
        assert_eq!(rows[KEY].alternate_paths.len(), BRANCH_LIMIT);
        assert_eq!(rows[KEY].history.len(), 1);
    }
}
