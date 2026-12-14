//! An explicitly main-targeted local system event can refer to one already
//! retained main-chat generation. A receipt is never used as transcript text.
//! No session name supplied to a history request can redirect the lookup.
use super::*;
use sha2::{Digest, Sha256};

const KEY: &str = "agent:main:main";
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_TIME: u64 = 8_640_000_000_000_000;
const HIDDEN: &str = "The chat for this run is unavailable. Refresh the run and try again.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Query {
    id: String,
    run_id: Option<String>,
    run_at_ms: Option<u64>,
    cursor: Option<String>,
    limit: Option<usize>,
}

impl Query {
    fn parse(req: &RpcRequestFrame) -> Result<Self, RpcDispatchOutcome> {
        let invalid = || {
            RpcDispatchOutcome::bad_request(
                "cron.history requires an id, exact runId or runAtMs and valid page bounds",
            )
        };
        let q: Self = session_ops::parse(req).map_err(|_| invalid())?;
        let valid = |id: &str| {
            !id.is_empty()
                && id.len() <= 512
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        if !valid(&q.id)
            || (q.run_id.is_none() && q.run_at_ms.is_none())
            || q.run_id.as_deref().is_some_and(|id| !valid(id))
            || q.run_at_ms.is_some_and(|ms| ms > MAX_TIME)
            || q.cursor
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 8192)
            || !(1..=200).contains(&q.limit.unwrap_or(100))
        {
            return Err(invalid());
        }
        Ok(q)
    }

    fn select<'a>(&self, cron: &'a CronState) -> Option<&'a CronRunLogEntry> {
        let mut rows = cron.run_logs.get(&self.id)?.iter().filter(|e| {
            e.job_id == self.id
                && self.run_id.as_ref().is_none_or(|id| id == &e.run_id)
                && self.run_at_ms.is_none_or(|ms| e.run_at_ms == Some(ms))
        });
        let record = rows.next()?;
        // Check ambiguity BEFORE checking transcript presence. An unbound
        // receipt at the same millisecond is still a second matching run.
        rows.next().is_none().then_some(record)
    }
}

fn hash(data: impl AsRef<[u8]>) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(data))
}

/// Captured by the dispatcher before a scheduler tick, never from client
/// history params. Only the opaque digest is saved with a retained receipt.
pub(super) struct MainChat {
    cron_store: String,
    session_store: String,
    generation: String,
}

impl MainChat {
    fn current(
        config: &Value,
        runtime: &SessionRuntimeState,
        entry: &SessionEntry,
    ) -> Option<Self> {
        let session_store = session_runtime_config_from_config(config)
            .store_path
            .unwrap_or_else(|| SESSION_STORE_PATH.to_owned());
        if runtime.store_path != session_store
            || config.pointer("/agents/ownership").is_some()
            || config.pointer("/gateway/roles/definitions").is_some()
            || entry.key != KEY
            || entry.session_id.is_empty()
            || entry.agent_id.as_deref() != Some(DEFAULT_AGENT_ID)
            || entry.exec_node.is_some()
            || entry.spawned_by.is_some()
            || entry.sidebar.archived()
            || entry.channel.as_deref().is_some_and(|s| s != "webchat")
            || entry.last_to.is_some()
            || entry.last_account_id.is_some()
            || entry.last_thread_id.is_some()
            || !entry
                .history
                .iter()
                .any(|e| e.kind == SessionHistoryKind::Send)
        {
            return None;
        }
        Some(Self {
            cron_store: cron_runtime_config_from_config(config)
                .store_path
                .unwrap_or_else(|| CRON_STORE_PATH.to_owned()),
            session_store,
            generation: entry.session_id.clone(),
        })
    }

    pub(super) fn binding(
        &self,
        store: &str,
        job: &CronJob,
        entry: &CronRunLogEntry,
    ) -> Option<String> {
        if store != self.cron_store
            || job.id != entry.job_id
            || job.agent_id.as_deref().unwrap_or(DEFAULT_AGENT_ID) != DEFAULT_AGENT_ID
            || job.session_target != "main"
            || job.session_key.as_deref() != Some(KEY)
            || !matches!(job.payload, CronPayload::SystemEvent { .. })
            || job.notify == Some(true)
            || job.delivery.as_ref().is_some_and(|d| d.mode != "none")
            || entry.status != Some(CronRunStatus::Ok)
            || entry.delivery_status != "not-requested"
        {
            return None;
        }
        Some(hash(
            json!([
                "local-cron-v1",
                store,
                self.session_store,
                job.id,
                job.created_at_ms,
                entry.run_id,
                entry.run_at_ms,
                KEY,
                self.generation,
                DEFAULT_AGENT_ID
            ])
            .to_string(),
        ))
    }
}

fn page(q: &Query, binding: &str, messages: &[Value]) -> Option<Value> {
    // Unlike an archived physical transcript, this is a bounded live window.
    // Reject pagination after an edit, append, branch switch or eviction.
    let mut fingerprint = Sha256::new();
    fingerprint.update(binding.as_bytes());
    for row in messages {
        let bytes = serde_json::to_vec(row).ok()?;
        fingerprint.update((bytes.len() as u64).to_be_bytes());
        fingerprint.update(bytes);
    }
    let window = BASE64_URL_SAFE_NO_PAD.encode(fingerprint.finalize());
    let offset = if let Some(cursor) = q.cursor.as_deref() {
        let bytes = BASE64_URL_SAFE_NO_PAD.decode(cursor).ok()?;
        let (token, offset): (String, usize) = serde_json::from_slice(&bytes).ok()?;
        if token != window || offset == 0 || offset >= messages.len() {
            return None;
        }
        offset
    } else {
        0
    };
    let end = messages.len().checked_sub(offset)?;
    let mut start = end;
    let mut bytes = 0;
    while start > 0 && end - start < q.limit.unwrap_or(100) {
        let size = serde_json::to_vec(&messages[start - 1]).ok()?.len() + 1;
        if bytes + size > MAX_BYTES - 16_384 {
            break;
        }
        bytes += size;
        start -= 1;
    }
    if start == end {
        return None;
    }
    let mut result = json!({"messages": &messages[start..end]});
    result["messages"][0]["parentId"] = Value::Null;
    if start > 0 {
        let next = serde_json::to_vec(&(window, messages.len() - start)).ok()?;
        result["nextCursor"] = json!(BASE64_URL_SAFE_NO_PAD.encode(next));
    }
    (serde_json::to_vec(&result).ok()?.len() <= MAX_BYTES).then_some(result)
}

impl RpcDispatcher {
    pub(super) async fn main_chat_for_tick(&self) -> Option<MainChat> {
        // Don't load an unrelated configured store as a side effect of a tick.
        let config = self.config.state.lock().await;
        let runtime = self.sessions.runtime.lock().await;
        let entries = self.sessions.entries.lock().await;
        MainChat::current(&config.config, &runtime, entries.get(KEY)?)
    }

    async fn read_bound_history(&self, q: &Query) -> Option<Value> {
        self.sync_cron_runtime_from_config().await.ok()?;
        self.sync_session_runtime_from_config().await.ok()?;
        // Use the same lock order as file reads. Selection, visibility,
        // generation, and the projected window refer to a single snapshot.
        let config = self.config.state.lock().await;
        let runtime = self.sessions.runtime.lock().await;
        let entries = self.sessions.entries.lock().await;
        let row = entries.get(KEY)?;
        let target = MainChat::current(&config.config, &runtime, row)?;
        if row.history.len() > MAX_SESSION_HISTORY_PER_SESSION
            || !row.history.iter().all(session_branches::ordinary_message)
        {
            return None;
        }
        let cron = self.cron.state.lock().await;
        let run = q.select(&cron)?;
        let binding = target.binding(&cron.store_path, cron.jobs.get(&q.id)?, run)?;
        if run.history_binding.as_ref() != Some(&binding) {
            return None;
        }
        let events = row.history.clone();
        drop(cron);
        drop(entries);
        drop(runtime);
        drop(config);
        page(q, &binding, &chat_reads::projected_messages(events, 12_000))
    }

    pub(crate) async fn cron_history_v4(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let q = match Query::parse(req) {
            Ok(q) => q,
            Err(e) => return e,
        };
        self.read_bound_history(&q).await.map_or_else(
            || RpcDispatchOutcome::Error {
                code: 503,
                message: HIDDEN.to_owned(),
                details: None,
            },
            RpcDispatchOutcome::Handled,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        chat_reads::tests::send,
        cron_v4::tests::{add, call, frame},
        tests::patch_config,
    };
    use super::*;
    use std::fs;

    fn local() -> Value {
        json!({
            "name":"Local reminder","enabled":true,
            "sessionTarget":"main","sessionKey":"main","wakeMode":"next-heartbeat",
            "schedule":{"kind":"every","everyMs":60_000},
            "payload":{"kind":"systemEvent","text":"this reminder is not a transcript"},
        })
    }

    async fn setup(rpc: &RpcDispatcher) {
        rpc.sync_session_runtime_from_config().await.unwrap();
        send(rpc, KEY, "m-1", "morning", "chat.local").await;
        send(rpc, KEY, "m-2", "afternoon", "agent.assistant.local").await;
        send(rpc, KEY, "m-3", "evening", "chat.local").await;
    }

    async fn execute(rpc: &RpcDispatcher, job: Value) -> Value {
        let task = call(rpc, "cron.add", job).await;
        call(rpc, "cron.run", json!({"id":task["id"], "mode":"force"})).await
    }

    fn selector(row: &Value) -> Value {
        json!({"id":row["jobId"],"runId":row["runId"]})
    }

    async fn fetch(rpc: &RpcDispatcher, args: Value) -> Value {
        match rpc.cron_history_v4(&frame("cron.history", args)).await {
            RpcDispatchOutcome::Handled(out) => out,
            other => panic!("expected bound chat: {other:?}"),
        }
    }

    async fn hidden(rpc: &RpcDispatcher, args: Value) {
        assert!(matches!(
            rpc.cron_history_v4(&frame("cron.history",args)).await,
            RpcDispatchOutcome::Error{code:503,message,details:None} if message == HIDDEN
        ));
    }

    #[tokio::test]
    async fn pages_real_retained_messages_without_disclosing_internal_identity_or_task_text() {
        let rpc = RpcDispatcher::new();
        setup(&rpc).await;
        let run = execute(&rpc, local()).await;
        let mut q = selector(&run);
        q["limit"] = json!(2);
        let first = fetch(&rpc, q.clone()).await;
        assert_eq!(first["messages"][0]["content"], "afternoon");
        assert_eq!(first["messages"][0]["role"], "assistant");
        assert_eq!(first["messages"][1]["content"], "evening");
        assert!(first["messages"][0]["parentId"].is_null());
        assert!(first.get("sessionId").is_none());
        assert!(first.get("sessionKey").is_none());
        assert!(run.get("historyBinding").is_none());
        assert!(!first.to_string().contains("reminder"));
        q["cursor"] = first["nextCursor"].clone();
        let last = fetch(&rpc, q.clone()).await;
        assert_eq!(last["messages"][0]["content"], "morning");
        assert_eq!(last["messages"].as_array().unwrap().len(), 1);
        assert!(last.get("nextCursor").is_none());
        let by_time = fetch(&rpc, json!({"id":run["jobId"],"runAtMs":run["runAtMs"]})).await;
        assert_eq!(by_time["messages"].as_array().unwrap().len(), 3);
        println!("cron-history-fixture:{}", json!([first, last, by_time]));

        let other = call(&rpc, "cron.run", json!({"id":run["jobId"]})).await;
        let mut moved = selector(&other);
        moved["cursor"] = q["cursor"].clone();
        hidden(&rpc, moved).await;
        send(
            &rpc,
            KEY,
            "m-4",
            "later in same chat",
            "agent.assistant.local",
        )
        .await;
        hidden(&rpc, q).await;
        assert_eq!(
            fetch(&rpc, selector(&run)).await["messages"][3]["content"],
            "later in same chat"
        );
    }

    #[tokio::test]
    async fn rejects_ambiguous_time_even_when_one_match_lacks_a_generation() {
        let rpc = RpcDispatcher::new();
        setup(&rpc).await;
        let run = execute(&rpc, local()).await;
        let id = run["jobId"].as_str().unwrap();
        {
            let mut cron = rpc.cron.state.lock().await;
            let mut twin = cron.run_logs[id][0].clone();
            twin.history_binding = None;
            twin.run_id = BASE64_URL_SAFE_NO_PAD.encode([2u8; 16]);
            cron_runs::append(&mut cron, twin);
        }
        hidden(&rpc, json!({"id":id,"runAtMs":run["runAtMs"]})).await;
        let mut exact = selector(&run);
        exact["runAtMs"] = run["runAtMs"].clone();
        assert_eq!(
            fetch(&rpc, exact.clone()).await["messages"][0]["content"],
            "morning"
        );
        exact["runAtMs"] = json!(0);
        hidden(&rpc, exact).await;
    }

    #[tokio::test]
    async fn receipt_is_not_permission_to_open_a_successor_or_different_session() {
        let rpc = RpcDispatcher::new();
        let early = execute(&rpc, local()).await;
        setup(&rpc).await;
        hidden(&rpc, selector(&early)).await;
        let run = execute(&rpc, local()).await;
        let mut other = local();
        other["sessionKey"] = json!("agent:main:session:other");
        send(
            &rpc,
            "agent:main:session:other",
            "x",
            "different",
            "chat.local",
        )
        .await;
        hidden(&rpc, selector(&execute(&rpc, other).await)).await;
        rpc.sessions.reset(KEY, "new".into()).await;
        send(&rpc, KEY, "f", "successor", "chat.local").await;
        hidden(&rpc, selector(&run)).await;
        let live = execute(&rpc, local()).await;
        call(&rpc, "cron.remove", json!({"id":live["jobId"]})).await;
        hidden(&rpc, selector(&live)).await;
    }

    #[tokio::test]
    async fn unbound_receipts_and_queries_do_not_implicitly_select_a_conversation() {
        let rpc = RpcDispatcher::new();
        setup(&rpc).await;
        let unbound = add(&rpc, "not session-scoped", true).await;
        let row = call(&rpc, "cron.run", json!({"id":unbound["id"]})).await;
        hidden(&rpc, selector(&row)).await;
        for (field, value) in [
            ("enabled", json!(false)),
            ("sessionTarget", json!("isolated")),
            ("agentId", json!("other")),
            ("payload", json!({"kind":"agentTurn","message":"prompt"})),
        ] {
            let mut job = local();
            job[field] = value;
            hidden(&rpc, selector(&execute(&rpc, job).await)).await;
        }
        let row = execute(&rpc, local()).await;
        for bad in [
            json!({}),
            json!({"id":"a"}),
            json!({"id":"a","runAtMs":8_640_000_000_000_001u64}),
            json!({"id":"a","runId":null}),
            json!({"id":"a","runId":"x","cursor":""}),
            json!({"id":"a","runId":"x","sessionKey":"main"}),
            json!({"id":"a","runId":"x","limit":201}),
            json!({"id":"a","runId":"x","limit":0}),
            json!({"id":"a","runId":"x","cursor":"a".repeat(8193)}),
        ] {
            assert!(matches!(
                rpc.cron_history_v4(&frame("cron.history", bad)).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        for cursor in ["bad!", "e30", "WzEsMl0"] {
            let mut q = selector(&row);
            q["cursor"] = json!(cursor);
            hidden(&rpc, q).await;
        }
        hidden(&rpc, json!({"id":"missing","runId":"run"})).await;
        patch_config(&rpc, json!({"agents":{"ownership":{}}})).await;
        hidden(&rpc, selector(&row)).await;
    }

    #[tokio::test]
    async fn due_tick_binds_only_the_existing_chat_and_is_not_an_external_delivery() {
        let rpc = RpcDispatcher::new();
        setup(&rpc).await;
        let job = call(&rpc, "cron.add", local()).await;
        let id = job["id"].as_str().unwrap();
        rpc.cron
            .state
            .lock()
            .await
            .jobs
            .get_mut(id)
            .unwrap()
            .state
            .next_run_at_ms = Some(0);
        assert_eq!(rpc.run_due_cron_jobs(1).await, 1);
        let record = rpc.cron.runs(id, 1).await.unwrap().remove(0);
        assert_eq!(record.delivery_status, "not-requested");
        let q = json!({"id":id,"runId":record.run_id});
        assert_eq!(
            fetch(&rpc, q.clone()).await["messages"][2]["content"],
            "evening"
        );
        rpc.sessions
            .entries
            .lock()
            .await
            .get_mut(KEY)
            .unwrap()
            .exec_node = Some("remote".into());
        hidden(&rpc, q).await;
    }

    #[tokio::test]
    async fn receipt_persists_only_opaque_binding_and_cannot_follow_a_copied_store() {
        let dir =
            std::env::temp_dir().join(format!("cron-binding-{}-{}", std::process::id(), now_ms()));
        fs::create_dir(&dir).unwrap();
        let schedule = dir.join("cron.json");
        let chat = dir.join("chat.json");
        let copy = dir.join("copy.json");
        let config = json!({"cron":{"storePath":schedule},"session":{"storePath":chat}});
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, config.clone()).await;
        setup(&rpc).await;
        let run = execute(&rpc, local()).await;
        let mut disk: Value = serde_json::from_slice(&fs::read(&schedule).unwrap()).unwrap();
        let receipt = &disk["runReceipts"][0];
        assert_eq!(receipt["historyBinding"].as_str().unwrap().len(), 43);
        for key in ["sessionId", "sessionKey", "messages", "summary", "error"] {
            assert!(receipt.get(key).is_none());
        }
        assert!(!receipt.to_string().contains("morning"));
        let fresh = RpcDispatcher::new();
        patch_config(&fresh, config.clone()).await;
        let query = selector(&run);
        assert_eq!(
            fetch(&fresh, query.clone()).await["messages"][0]["content"],
            "morning"
        );
        fs::copy(&schedule, &copy).unwrap();
        patch_config(&fresh, json!({"cron":{"storePath":copy}})).await;
        hidden(&fresh, query.clone()).await;

        disk["runReceipts"][0]["historyBinding"] = json!("invalid");
        fs::write(&schedule, disk.to_string()).unwrap();
        let invalid = RpcDispatcher::new();
        assert!(invalid
            .cron
            .apply_runtime_config(CronRuntimeConfig {
                enabled: None,
                store_path: Some(schedule.to_string_lossy().into_owned()),
            })
            .await
            .is_err());
        disk["runReceipts"][0]
            .as_object_mut()
            .unwrap()
            .remove("historyBinding");
        fs::write(&schedule, disk.to_string()).unwrap();
        let legacy = RpcDispatcher::new();
        patch_config(&legacy, config).await;
        hidden(&legacy, query).await;
        for file in [schedule, chat, copy] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn budget_counts_bytes_after_json_escaping() {
        let messages = (0..90)
            .map(|i| json!({"id":i,"content":"\u{0001}".repeat(12_000)}))
            .collect::<Vec<_>>();
        let q = Query::parse(&frame(
            "cron.history",
            json!({"id":"a","runAtMs":0,"limit":200}),
        ))
        .unwrap();
        let first = page(&q, "test", &messages).unwrap();
        assert!(serde_json::to_vec(&first).unwrap().len() <= MAX_BYTES);
        assert!(first["messages"].as_array().unwrap().len() < messages.len());
        assert!(first["nextCursor"].is_string());
    }
}
