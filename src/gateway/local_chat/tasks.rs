//! Same-device, in-memory task suggestions. Only an explicit admin may
//! accept onto an existing idle loopback session. The cwd is metadata, never
//! used for filesystem access. No worktree, cloud or command execution.
use super::*;
use crate::gateway::session_feedback::Principal;

const MAX_RECORDS: usize = 100;
const MAX_BYTES: usize = 2 * 1024 * 1024;

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        "tasksuggestions.list"
            | "tasksuggestions.create"
            | "tasksuggestions.dismiss"
            | "tasksuggestions.accept"
    )
}

#[derive(Deserialize, serde::Serialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    title: String,
    prompt: String,
    tldr: String,
    cwd: String,
    session_key: String,
    agent_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filter {
    session_key: Option<String>,
    agent_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Dismiss {
    task_id: String,
    reason: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Accept {
    task_id: String,
    mode: String,
}

enum Action {
    List(Option<String>),
    Create(Create),
    Dismiss(String),
    Accept(String),
}
type Checked<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid or unsupported local task suggestion";
const MISSING: &str = "task suggestion unavailable";
const EXPIRED: &str = "task suggestion source session changed";

fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
fn token(text: &str, max: usize) -> bool {
    !text.is_empty() && text.encode_utf16().count() <= max && !text.chars().any(char::is_control)
}
fn valid_text(text: &str, max: usize) -> bool {
    !trim(text).is_empty() && text.encode_utf16().count() <= max && !text.contains('\0')
}
impl Action {
    fn parse(req: &RpcRequestFrame, actor: &Principal) -> Checked<Self> {
        let p = &req.params;
        if !p
            .as_object()
            .is_some_and(|m| m.values().all(|v| !v.is_null()))
            || p.to_string().len() > 256 * 1024
        {
            return Err(INVALID);
        }
        let write = actor.admin || actor.writer;
        match normalize(&req.method).as_str() {
            "tasksuggestions.list" => {
                let filter: Filter = decode_params(p).map_err(|_| INVALID)?;
                let agent = filter.agent_id.as_deref();
                if agent.is_some_and(|id| id != DEFAULT_AGENT_ID) {
                    return Err(INVALID);
                }
                let key = filter
                    .session_key
                    .as_deref()
                    .map(|key| check_agent(key, agent))
                    .transpose()?;
                Ok(Self::List(key))
            }
            "tasksuggestions.create" if write => {
                let mut input: Create = decode_params(p).map_err(|_| INVALID)?;
                if !valid_text(&input.title, 60)
                    || !valid_text(&input.prompt, 32768)
                    || !valid_text(&input.tldr, 1024)
                    || !token(&input.cwd, 4096)
                    || !Path::new(&input.cwd).is_absolute()
                {
                    return Err(INVALID);
                }
                input.title = trim(&input.title).to_owned();
                input.prompt = trim(&input.prompt).to_owned();
                input.tldr = trim(&input.tldr).to_owned();
                input.session_key = check_agent(&input.session_key, input.agent_id.as_deref())?;
                input.agent_id = Some(DEFAULT_AGENT_ID.into());
                Ok(Self::Create(input))
            }
            "tasksuggestions.dismiss" if write => {
                let d: Dismiss = decode_params(p).map_err(|_| INVALID)?;
                if !token(&d.task_id, 128)
                    || d.reason
                        .as_ref()
                        .is_some_and(|r| r.encode_utf16().count() > 1024 || r.contains('\0'))
                {
                    return Err(INVALID);
                }
                Ok(Self::Dismiss(d.task_id))
            }
            "tasksuggestions.accept" if actor.admin => {
                let a: Accept = decode_params(p).map_err(|_| INVALID)?;
                if !token(&a.task_id, 128) || a.mode != "session" {
                    return Err(INVALID);
                }
                Ok(Self::Accept(a.task_id))
            }
            _ => Err(INVALID),
        }
    }
}
#[derive(Eq, PartialEq, Copy, Clone)]
enum Phase {
    Pending,
    Dismissed,
    Accepted,
}
struct Record {
    owner: String,
    session_id: String,
    store: String,
    id: String,
    phase: Phase,
    input: Create,
    created_at: u64,
    bytes: usize,
}
impl Record {
    fn new(owner: &str, input: Create, session: &SessionEntry, store: &str) -> Checked<Self> {
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes).map_err(|_| "task ID unavailable")?;
        bytes[6] = (bytes[6] & 15) | 64;
        bytes[8] = (bytes[8] & 63) | 128;
        let s = format!("{:032x}", u128::from_be_bytes(bytes));
        let id = format!(
            "task_{}-{}-{}-{}-{}",
            &s[..8],
            &s[8..12],
            &s[12..16],
            &s[16..20],
            &s[20..]
        );
        let mut record = Self {
            owner: owner.into(),
            session_id: session.session_id.clone(),
            store: store.into(),
            id,
            phase: Phase::Pending,
            input,
            created_at: now_ms(),
            bytes: 0,
        };
        record.bytes = record.value().to_string().len() + 1;
        Ok(record)
    }
    fn value(&self) -> Value {
        let mut data = json!(&self.input);
        data["id"] = json!(self.id);
        data["createdAt"] = json!(self.created_at);
        data
    }
    fn current(&self, store: &str, rows: &HashMap<String, SessionEntry>) -> bool {
        self.store == store
            && rows
                .get(&self.input.session_key)
                .is_some_and(|row| row.session_id == self.session_id && !row.sidebar.archived())
    }
    fn resolution(&self, peer: &presence::Peer, status: &str) {
        debug_assert_eq!(peer.profile(), self.owner);
        peer.task_notice(json!({"action":"resolved","taskId":self.id,"resolution":status}));
    }
}

// No provider I/O is held under this lock. Queue -> turn admission -> session;
// no path in the opposite order. Claim and receipt become visible atomically.
#[derive(Default)]
pub(crate) struct Hub(Mutex<VecDeque<Record>>);

pub(crate) struct Caller<'a> {
    pub peer: &'a presence::Peer,
    pub principal: &'a Principal,
    pub chat: Option<&'a Arc<LocalChat>>,
    pub connection: &'a str,
    pub out: &'a mpsc::Sender<Message>,
}
fn snapshot(q: &VecDeque<Record>, owner: &str, filter: Option<&str>) -> Value {
    let suggestions = q
        .iter()
        .rev()
        .filter(|r| {
            r.owner == owner
                && r.phase == Phase::Pending
                && filter.is_none_or(|key| r.input.session_key == key)
        })
        .map(Record::value)
        .collect::<Vec<_>>();
    json!({"suggestions":suggestions})
}
fn insert(q: &mut VecDeque<Record>, peer: &presence::Peer, record: Record) -> Checked<Value> {
    if q.iter().any(|prior| prior.id == record.id) {
        return Err("task ID unavailable");
    }
    let mut count = q.len() + 1;
    let mut size = 1 + record.bytes + q.iter().map(|r| r.bytes).sum::<usize>();
    let mut remove = HashSet::new();
    // Evict oldest resolved items first, never another device's suggestion.
    for phase in [Phase::Dismissed, Phase::Accepted, Phase::Pending] {
        for (index, prior) in q.iter().enumerate() {
            if count <= MAX_RECORDS && size <= MAX_BYTES {
                break;
            }
            if prior.owner == record.owner && prior.phase == phase {
                remove.insert(index);
                count -= 1;
                size -= prior.bytes;
            }
        }
    }
    if count > MAX_RECORDS || size > MAX_BYTES {
        return Err("task suggestion registry is busy");
    }
    let mut i = 0;
    q.retain(|prior| {
        let keep = !remove.contains(&i);
        i += 1;
        if !keep && prior.phase == Phase::Pending {
            prior.resolution(peer, "expired")
        }
        keep
    });
    let item = record.value();
    peer.task_notice(json!({"action":"created","suggestion":item}));
    let result = json!({"taskId":record.id,"suggestion":item});
    q.push_back(record);
    Ok(result)
}

impl Hub {
    async fn operate(
        &self,
        rpc: &RpcDispatcher,
        action: Action,
        caller: &Caller<'_>,
    ) -> Checked<(Value, Option<Job>)> {
        let peer = caller.peer;
        let owner = peer.profile();
        rpc.sync_session_runtime_from_config()
            .await
            .map_err(|_| "session store unavailable")?;
        let mut q = self.0.lock().await;
        let registry = &rpc.sessions;
        let runtime = registry.runtime.lock().await;
        let rows = registry.entries.lock().await;
        q.retain(|item| {
            let keep = item.owner != owner || item.current(&runtime.store_path, &rows);
            if !keep && item.phase == Phase::Pending {
                item.resolution(peer, "expired")
            }
            keep
        });
        let value = match action {
            Action::List(key) => snapshot(&q, owner, key.as_deref()),
            Action::Create(input) => {
                let row = rows
                    .get(&input.session_key)
                    .filter(|row| !row.sidebar.archived())
                    .ok_or(EXPIRED)?;
                let record = Record::new(owner, input, row, &runtime.store_path)?;
                insert(&mut q, peer, record)?
            }
            Action::Dismiss(id) => {
                let found = q
                    .iter_mut()
                    .find(|r| r.owner == owner && r.id == id && r.phase == Phase::Pending);
                let dismissed = found.is_some();
                if let Some(item) = found {
                    item.phase = Phase::Dismissed;
                    item.resolution(peer, "dismissed");
                }
                json!({"taskId":id,"dismissed":dismissed})
            }
            Action::Accept(id) => {
                let chat = caller
                    .chat
                    .ok_or("task acceptance requires configured loopback chat")?;
                let item = q
                    .iter_mut()
                    .find(|r| r.owner == owner && r.id == id)
                    .ok_or(MISSING)?;
                let reply = json!({"taskId":id,"key":item.input.session_key});
                match item.phase {
                    Phase::Accepted => return Ok((reply, None)),
                    Phase::Dismissed => return Err(MISSING),
                    Phase::Pending => {}
                }
                // Drop both session locks, then compare both store and generation
                // again under the same locks used to persist the new local turn.
                drop(rows);
                drop(runtime);
                let prompt = &item.input.prompt;
                if is_chat_stop_command_text(prompt) {
                    return Err("task suggestion must be a text turn");
                }
                let turn = RpcRequestFrame {
                    id: id.clone(),
                    method: "chat.send".into(),
                    params: json!({
                        "sessionKey":item.input.session_key,"sessionId":item.session_id,
                        "agentId":DEFAULT_AGENT_ID,"message":prompt,
                        "suppressCommandInterpretation":true,
                        "idempotencyKey":format!("task-suggestion:{id}")
                    }),
                };
                let (_, job) = chat
                    .admit_bound(&turn, caller.connection, Some(&item.store))
                    .await?;
                let job = job.ok_or("task suggestion turn already exists")?;
                item.phase = Phase::Accepted;
                item.resolution(peer, "accepted");
                return Ok((reply, Some(job)));
            }
        };
        Ok((value, None))
    }

    pub(crate) async fn dispatch(
        &self,
        rpc: &RpcDispatcher,
        req: &RpcRequestFrame,
        caller: Option<Caller<'_>>,
    ) -> Option<RpcDispatchOutcome> {
        let Some(caller) = caller else {
            return Some(RpcDispatchOutcome::bad_request(
                "task suggestions require a signed operator and active profile",
            ));
        };
        let action = match Action::parse(req, caller.principal) {
            Ok(a) => a,
            Err(e) => return Some(RpcDispatchOutcome::bad_request(e)),
        };
        match self.operate(rpc, action, &caller).await {
            Ok((payload, Some(job))) => {
                let chat = caller.chat.expect("accepted jobs always have a chat");
                chat.acknowledge(req, Ok((payload, Some(job))), caller.out)
                    .await;
                None
            }
            Ok((payload, None)) => Some(RpcDispatchOutcome::Handled(payload)),
            Err(reason) => Some(RpcDispatchOutcome::bad_request(reason)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use crate::gateway::cron_v4::tests::frame;
    use tokio::net::TcpListener;

    fn actor(c: &str, writer: bool, admin: bool) -> Principal {
        Principal {
            verified_key_id: c.repeat(64),
            writer,
            admin,
        }
    }
    fn proposal(title: &str) -> Value {
        json!({"title":title,"prompt":"  Write the next paragraph. ","tldr":" A draft  ",
               "cwd":if cfg!(windows){r"C:\sandbox"}else{"/sandbox"},"sessionKey":"agent:main:main"})
    }
    fn request(m: &str, p: Value, caller: &Caller<'_>) -> Action {
        Action::parse(&frame(m, p), caller.principal).unwrap()
    }
    async fn run(
        hub: &Hub,
        rpc: &RpcDispatcher,
        caller: &Caller<'_>,
        method: &str,
        p: Value,
    ) -> Value {
        let (reply, job) = hub
            .operate(rpc, request(method, p, caller), caller)
            .await
            .unwrap();
        assert!(job.is_none());
        reply
    }
    async fn session(rpc: &RpcDispatcher) {
        let key = "agent:main:main";
        rpc.sync_session_runtime_from_config().await.unwrap();
        rpc.sessions
            .entries
            .lock()
            .await
            .insert(key.into(), SessionEntry::new(key));
    }

    #[tokio::test]
    async fn task_queue_is_scoped_to_profile_generation_and_authority() {
        let hub = Hub::default();
        let rpc = RpcDispatcher::new();
        let peers = presence::Registry::default();
        let a = peers.join("owner".into(), "a").unwrap();
        let b = peers.join("second".into(), "b").unwrap();
        let mut notices = a.watch_notices().unwrap();
        let other = b.watch_notices().unwrap();
        let (tx, _rx) = mpsc::channel(4);
        let writer = actor("a", true, false);
        let admin = actor("b", false, true);
        let read = actor("a", false, false);
        let primary = Caller {
            peer: &a,
            principal: &writer,
            chat: None,
            connection: "a",
            out: &tx,
        };
        let reader = Caller {
            peer: &a,
            principal: &read,
            chat: None,
            connection: "c",
            out: &tx,
        };
        let outsider = Caller {
            peer: &b,
            principal: &admin,
            chat: None,
            connection: "b",
            out: &tx,
        };
        let create = proposal(" First ");
        let method = "taskSuggestions.create";
        assert!(hub
            .operate(&rpc, request(method, create.clone(), &primary), &primary)
            .await
            .is_err());
        session(&rpc).await;
        for (field, value) in [
            ("cwd", json!("./not-absolute")),
            ("prompt", json!(" ")),
            ("title", json!("x".repeat(61))),
            ("sessionKey", json!("agent:other:main")),
            ("agentId", json!("other")),
            ("id", json!("forged")),
            ("prompt", json!("x".repeat(32769))),
            ("tldr", json!(null)),
        ] {
            let mut bad = create.clone();
            bad[field] = value;
            assert!(
                Action::parse(&frame(method, bad), &writer).is_err(),
                "{field}"
            );
        }
        assert!(Action::parse(&frame(method, create.clone()), &read).is_err());
        let result = run(&hub, &rpc, &primary, method, create.clone()).await;
        let id = &result["taskId"];
        assert_eq!(result["suggestion"]["title"], "First");
        assert_eq!(result["suggestion"]["prompt"], "Write the next paragraph.");
        let event = notices.try_recv().unwrap();
        assert_eq!(event["event"], "task.suggestion");
        assert_eq!(event["payload"]["suggestion"], result["suggestion"]);
        let next = run(&hub, &rpc, &primary, method, proposal("Second")).await;
        let _ = notices.try_recv().unwrap();
        let list = run(
            &hub,
            &rpc,
            &reader,
            "taskSuggestions.list",
            json!({"agentId":"main"}),
        )
        .await;
        assert_eq!(
            list["suggestions"],
            json!([next["suggestion"], result["suggestion"]])
        );
        let other_list = run(&hub, &rpc, &outsider, "taskSuggestions.list", json!({})).await;
        assert_eq!(other_list["suggestions"], json!([]));
        let dismiss = json!({"taskId":id,"reason":"No thanks"});
        let denied = run(
            &hub,
            &rpc,
            &outsider,
            "taskSuggestions.dismiss",
            dismiss.clone(),
        )
        .await;
        assert_eq!(denied["dismissed"], false);
        assert!(Action::parse(&frame("taskSuggestions.dismiss", dismiss.clone()), &read).is_err());
        let removed = run(
            &hub,
            &rpc,
            &primary,
            "taskSuggestions.dismiss",
            dismiss.clone(),
        )
        .await;
        assert_eq!(removed["dismissed"], true);
        let notice = notices.try_recv().unwrap();
        let again = run(&hub, &rpc, &primary, "taskSuggestions.dismiss", dismiss).await;
        assert_eq!(again["dismissed"], false);
        assert!(notices.is_empty());
        assert!(other.is_empty());
        // Replace the generation without removing the logical key.
        session(&rpc).await;
        let empty = run(&hub, &rpc, &reader, "taskSuggestions.list", json!({})).await;
        assert_eq!(empty["suggestions"], json!([]));
        let expired = notices.try_recv().unwrap();
        assert_eq!(expired["payload"]["resolution"], "expired");
        assert!(other.is_empty());
        println!(
            "task-queue-fixture:{}",
            json!([
                result,
                event["payload"],
                next,
                list,
                other_list,
                denied,
                removed,
                notice["payload"],
                again,
                empty,
                expired["payload"]
            ])
        );
    }

    #[tokio::test]
    async fn accepting_a_task_starts_exactly_one_normal_local_turn() -> anyhow::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let rpc = Arc::new(RpcDispatcher::new());
        let chat = LocalChat::new(
            LocalChatConfig {
                address: listener.local_addr()?,
                model: "fixture".to_string(),
                enable_suggestions: false,
                enable_companion: false,
            },
            rpc.clone(),
        )?;
        session(&rpc).await;
        let hub = Hub::default();
        let peers = presence::Registry::default();
        let peer = peers.join("me".into(), "sdk").unwrap();
        let other = peers.join("stranger".into(), "alt").unwrap();
        let mut notices = peer.watch_notices().unwrap();
        let admin = actor("a", false, true);
        let separate = actor("b", false, true);
        let writer = actor("a", true, false);
        let (tx, mut rx) = mpsc::channel(8);
        let caller = Caller {
            peer: &peer,
            principal: &admin,
            chat: Some(&chat),
            connection: "sdk",
            out: &tx,
        };
        let not_owner = Caller {
            peer: &other,
            principal: &separate,
            chat: Some(&chat),
            connection: "alt",
            out: &tx,
        };
        let create = run(
            &hub,
            &rpc,
            &caller,
            "taskSuggestions.create",
            proposal("Next paragraph"),
        )
        .await;
        let _ = notices.try_recv().unwrap();
        let id = &create["taskId"];
        let method = "taskSuggestions.accept";
        let req = frame(method, json!({"taskId":id,"mode":"session"}));
        assert!(Action::parse(&req, &writer).is_err());
        assert!(hub
            .operate(&rpc, Action::parse(&req, &separate).unwrap(), &not_owner)
            .await
            .is_err());
        for alt in [
            json!({"taskId":id}),
            json!({"taskId":id,"mode":"local"}),
            json!({"taskId":id,"mode":"cloud"}),
            json!({"taskId":id,"mode":"worktree"}),
            json!({"taskId":id,"mode":"session","cwd":"."}),
            json!({"taskId":id,"mode":"session","cloudProfileId":"x"}),
        ] {
            assert!(Action::parse(&frame(method, alt), &admin).is_err())
        }
        // A rejected admission must not consume the suggestion.
        {
            let mut entries = rpc.sessions.entries.lock().await;
            entries.get_mut("agent:main:main").unwrap().model_override = Some("different".into());
        }
        assert!(hub
            .operate(&rpc, Action::parse(&req, &admin).unwrap(), &caller)
            .await
            .is_err());
        assert_eq!(
            run(&hub, &rpc, &caller, "taskSuggestions.list", json!({})).await["suggestions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        rpc.sessions
            .entries
            .lock()
            .await
            .get_mut("agent:main:main")
            .unwrap()
            .model_override = None;
        let response =
            json!({"choices":[{"message":{"role":"assistant","content":"Once upon a time."}}]});
        let service = tokio::spawn(async move { fixture(&listener, response).await });
        let (a, b) = tokio::join!(
            hub.operate(&rpc, Action::parse(&req, &admin).unwrap(), &caller),
            hub.operate(&rpc, Action::parse(&req, &admin).unwrap(), &caller)
        );
        let (reply, one) = a.unwrap();
        let (replay, two) = b.unwrap();
        assert_ne!(one.is_some(), two.is_some());
        assert_eq!(reply, replay);
        assert_eq!(reply, json!({"taskId":id,"key":"agent:main:main"}));
        let resolved = notices.try_recv().unwrap();
        assert_eq!(resolved["payload"]["resolution"], "accepted");
        assert!(notices.is_empty());
        chat.acknowledge(&req, Ok((reply.clone(), one.or(two))), &tx)
            .await;
        let receive = |msg: Message| serde_json::from_str::<Value>(msg.to_text().unwrap()).unwrap();
        let ack = receive(
            tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await?
                .unwrap(),
        );
        assert_eq!(ack["payload"], reply);
        let sent = tokio::time::timeout(Duration::from_secs(5), service).await???;
        assert_eq!(sent["model"], "fixture");
        let messages = sent["messages"].as_array().unwrap();
        assert_eq!(
            messages.last().unwrap()["content"],
            "Write the next paragraph."
        );
        assert!(sent.get("tools").is_none());
        let complete = receive(
            tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await?
                .unwrap(),
        );
        assert_eq!(complete["event"], "chat");
        assert_eq!(complete["payload"]["state"], "final");
        assert_eq!(
            complete["payload"]["runId"],
            format!("task-suggestion:{}", id.as_str().unwrap())
        );
        assert_eq!(
            rpc.sessions.entries.lock().await["agent:main:main"]
                .history
                .len(),
            2
        );
        let dismissed = run(
            &hub,
            &rpc,
            &caller,
            "taskSuggestions.dismiss",
            json!({"taskId":id}),
        )
        .await;
        assert_eq!(dismissed["dismissed"], false);
        println!(
            "task-accept-fixture:{}",
            json!([create, reply, replay, resolved["payload"], dismissed])
        );
        chat.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn task_queue_evicts_resolved_rows_before_live_work_and_caps_bytes() {
        let registry = presence::Registry::default();
        let peer = registry.join("a".into(), "1").unwrap();
        let outsider = registry.join("b".into(), "2").unwrap();
        let source = SessionEntry::new("agent:main:main");
        let writer = actor("a", true, false);
        let item = |n: usize, owner: &str, size: usize| {
            let mut fields = proposal(&format!("Item {n}"));
            fields["prompt"] = json!("x".repeat(size));
            let Action::Create(task) =
                Action::parse(&frame("taskSuggestions.create", fields), &writer).unwrap()
            else {
                panic!()
            };
            Record::new(owner, task, &source, "").unwrap()
        };
        let mut q = VecDeque::new();
        for i in 0..MAX_RECORDS {
            insert(&mut q, &peer, item(i, "a", 40)).unwrap();
        }
        assert!(insert(&mut q, &outsider, item(0, "b", 40)).is_err());
        assert_eq!(q.len(), MAX_RECORDS);
        q[7].phase = Phase::Accepted;
        q[9].phase = Phase::Dismissed;
        let mut outcomes = Vec::new();
        for i in 100..103 {
            insert(&mut q, &peer, item(i, "a", 40)).unwrap();
            assert_eq!(q.len(), MAX_RECORDS);
            outcomes.push(
                snapshot(&q, "a", None)["suggestions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s["title"].clone())
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(q[0].input.title, "Item 1");
        assert!(q
            .iter()
            .all(|r| r.input.title != "Item 7" && r.input.title != "Item 9"));
        for i in 103..203 {
            insert(&mut q, &peer, item(i, "a", 32768)).unwrap();
        }
        assert!(q.len() < MAX_RECORDS);
        assert!(q.iter().map(|r| r.bytes).sum::<usize>() < MAX_BYTES);
        println!("task-retention-fixture:{}", json!(outcomes));
    }
}
