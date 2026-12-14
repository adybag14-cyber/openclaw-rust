//! A connection-local, metadata-only journal of accepted loopback turns.
//! Projection of already-retained runs, not a persistent security log.
//! The public references are never the caller's idempotency key.
use super::*;

const MAX_SAFE: u64 = (1 << 53) - 1;
const RETAIN: u64 = 30 * 24 * 60 * 60_000;

pub(super) fn collect(cfg: &Value) -> bool {
    cfg.pointer("/agents/ownership").is_none()
        && cfg.pointer("/gateway/roles/definitions").is_none()
        && cfg.get("logging").is_none_or(Value::is_object)
        && cfg.pointer("/logging/audit").is_none_or(Value::is_object)
        && cfg
            .pointer("/logging/audit/enabled")
            .is_none_or(|v| v == true)
}

#[derive(Clone, Copy)]
struct Tick {
    sequence: u64,
    at: u64,
}

#[derive(Default)]
pub(super) struct Counters(HashMap<String, u64>);
impl Counters {
    fn tick(&mut self, owner: &str, at: u64) -> Option<Tick> {
        let n = self.0.get_mut(owner)?;
        *n = n.checked_add(1).filter(|x| *x <= MAX_SAFE)?;
        Some(Tick { sequence: *n, at })
    }

    pub(super) fn start(&mut self, owner: &str, store: &str, at: u64) -> Option<Marks> {
        // Only active connections have queryable counters. A full journal
        // must not interfere with model inference or delivery.
        if owner.is_empty()
            || store.is_empty()
            || (self.0.len() >= RUN_WINDOW && !self.0.contains_key(owner))
        {
            return None;
        }
        self.0.entry(owner.to_owned()).or_default();
        Some(Marks {
            start: self.tick(owner, at)?,
            end: None,
            store: Sha256::digest(store.as_bytes()).into(),
        })
    }

    pub(super) fn finish(&mut self, run: &mut Run, at: u64, timed_out: bool) {
        let phase = match run.status {
            Status::Running | Status::Aborting => return,
            Status::Completed => Phase::Completed,
            Status::Failed if timed_out => Phase::TimedOut,
            Status::Failed => Phase::Failed,
            Status::Aborted => Phase::Cancelled,
        };
        let Some(marks) = run.audit.as_mut() else {
            return;
        };
        if marks.end.is_none() {
            marks.end = self.tick(&run.owner, at).map(|tick| (tick, phase));
        }
    }

    pub(super) fn disconnect(&mut self, owner: &str) {
        self.0.remove(owner);
    }
}

pub(super) struct Marks {
    start: Tick,
    end: Option<(Tick, Phase)>,
    store: [u8; 32],
}

// Only agent lifecycle events are observed. A message/tool filter must not
// accidentally expand to every local run or claim full channel coverage.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Query {
    agent_id: Option<String>,
    session_key: Option<String>,
    run_id: Option<String>,
    kind: Option<String>,
    status: Option<String>,
    after: Option<u64>,
    before: Option<u64>,
    limit: Option<usize>,
    cursor: Option<String>,
}

struct Filter {
    activity: bool,
    session_key: Option<String>,
    run_id: Option<String>,
    status: Option<String>,
    first: u64,
    last: u64,
    limit: usize,
    cursor: Option<u64>,
}

type ResultPage<T> = Result<T, RpcDispatchOutcome>;
fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("invalid or unsupported local audit query")
}
fn unavailable() -> RpcDispatchOutcome {
    RpcDispatchOutcome::internal_error("local audit view unavailable")
}

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        normalize(method).as_str(),
        "audit.list" | "audit.activity.list"
    )
}

impl Filter {
    fn decode(req: &RpcRequestFrame) -> ResultPage<Self> {
        let activity = match normalize(&req.method).as_str() {
            "audit.list" => false,
            "audit.activity.list" => true,
            _ => return Err(invalid()),
        };
        let q: Query = session_ops::parse(req)?;
        if q.agent_id.as_deref().is_some_and(|a| a != DEFAULT_AGENT_ID)
            || q.kind.as_deref().is_some_and(|k| k != "agent_run")
            || q.status.as_deref().is_some_and(|s| {
                !matches!(
                    s,
                    "started" | "succeeded" | "failed" | "cancelled" | "timed_out" | "blocked"
                )
            })
            || q.run_id.as_deref().is_some_and(|s| {
                s.len() > 256 || s.is_empty() || s.trim() != s || s.chars().any(char::is_control)
            })
        {
            return Err(invalid());
        }
        let session_key = q
            .session_key
            .map(|k| check_agent(&k, None).map_err(|_| invalid()))
            .transpose()?;
        let limit = q.limit.unwrap_or(100);
        let first = q.after.unwrap_or(0);
        let last = q.before.unwrap_or(MAX_SAFE);
        if !(1..=500).contains(&limit) || first > last || last > MAX_SAFE {
            return Err(invalid());
        }
        let cursor = q
            .cursor
            .map(|s| {
                let trimmed = s.trim();
                if !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(invalid());
                }
                let n = trimmed.parse::<u64>().map_err(|_| invalid())?;
                if n == 0 || n > MAX_SAFE {
                    return Err(invalid());
                }
                Ok(n)
            })
            .transpose()?;
        Ok(Self {
            activity,
            session_key,
            run_id: q.run_id,
            status: q.status,
            first,
            last,
            limit,
            cursor,
        })
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Started,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}
impl Phase {
    fn fields(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Self::Started => ("agent.run.started", "started", None),
            Self::Completed => ("agent.run.finished", "succeeded", None),
            Self::Failed => ("agent.run.finished", "failed", Some("run_failed")),
            Self::Cancelled => ("agent.run.finished", "cancelled", Some("run_cancelled")),
            Self::TimedOut => ("agent.run.finished", "timed_out", Some("run_timed_out")),
        }
    }
}
struct Record {
    run_ref: String,
    tick: Tick,
    phase: Phase,
}
fn opaque(owner: &str, seq: u64) -> String {
    // The connection ID is drawn by the gateway, not supplied by a client.
    // Do not derive public references from request text or raw run IDs.
    let mut h = Sha256::new();
    h.update(b"local-audit-v1:");
    h.update(owner.as_bytes());
    h.update(seq.to_be_bytes());
    format!("local-{:x}", h.finalize())
}

impl Record {
    fn publish(self, activity: bool) -> Value {
        let (action, status, code) = self.phase.fields();
        let n = self.tick.sequence;
        let mut shape = json!({
            "kind":"agent_run","eventId":format!("{}:{n}",self.run_ref),
            "sequence":n,"sourceSequence":n,"occurredAt":self.tick.at,
            "action":action,"status":status,
            "actor":{"type":"agent","id":DEFAULT_AGENT_ID},
            "agentId":DEFAULT_AGENT_ID,"runId":self.run_ref,
            "redaction":"metadata_only"
        });
        if let Some(code) = code {
            shape["errorCode"] = json!(code);
        }
        if activity {
            shape["schemaVersion"] = json!(1);
            shape["eventType"] = json!("agent_run");
        }
        shape
    }
}

impl Filter {
    #[cfg(test)]
    fn page(
        &self,
        owner: &str,
        ledger: &Ledger,
        store: &str,
        rows: &HashMap<String, SessionEntry>,
    ) -> ResultPage<Value> {
        self.at(owner, ledger, store, rows, 530)
    }
    fn at(
        &self,
        owner: &str,
        ledger: &Ledger,
        store: &str,
        rows: &HashMap<String, SessionEntry>,
        now: u64,
    ) -> ResultPage<Value> {
        if ledger.closed || owner.is_empty() || store.is_empty() {
            return Err(unavailable());
        }
        if !ledger.audit.0.contains_key(owner) && ledger.runs.values().any(|run| run.owner == owner)
        {
            return Err(unavailable());
        }
        let boundary: [u8; 32] = Sha256::digest(store.as_bytes()).into();
        let mut records = Vec::new();
        let first = self.first.max(now.saturating_sub(RETAIN));
        for run in ledger.runs.values().filter(|r| r.owner == owner) {
            let Some(marks) = &run.audit else { continue };
            if marks.store != boundary
                || self.session_key.as_ref().is_some_and(|key| *key != run.key)
            {
                continue;
            }
            if !rows.get(&run.key).is_some_and(|row| {
                row.session_id == run.session_id && session_files::live(row, &run.key)
            }) {
                continue;
            }
            let reference = opaque(owner, marks.start.sequence);
            if self.run_id.as_ref().is_some_and(|r| r != &reference) {
                continue;
            }
            let start = (marks.start, Phase::Started);
            for (tick, phase) in std::iter::once(start).chain(marks.end) {
                if tick.at < first
                    || tick.at > self.last
                    || self
                        .status
                        .as_deref()
                        .is_some_and(|s| s != phase.fields().1)
                {
                    continue;
                }
                if let Some(cursor) = self.cursor {
                    if tick.sequence >= cursor {
                        continue;
                    }
                }
                records.push(Record {
                    run_ref: reference.clone(),
                    tick,
                    phase,
                });
            }
        }
        records.sort_unstable_by_key(|row| std::cmp::Reverse(row.tick.sequence));
        let more = records.len() > self.limit;
        records.truncate(self.limit);
        let next = records
            .last()
            .filter(|_| more)
            .map(|row| row.tick.sequence.to_string());
        let events = records
            .into_iter()
            .map(|r| r.publish(self.activity))
            .collect::<Vec<_>>();
        let mut result = json!({"events":events});
        if let Some(cursor) = next {
            result["nextCursor"] = json!(cursor);
        }
        Ok(result)
    }
}

impl LocalChat {
    pub(crate) async fn audit<T>(
        &self,
        req: &RpcRequestFrame,
        owner: &str,
        signed: bool,
        authority: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        if !signed {
            return invalid();
        }
        let filter = match Filter::decode(req) {
            Ok(f) => f,
            Err(error) => return error,
        };
        // Never create a session or switch stores on a metadata-only read.
        // Take the same ledger first as dispatch, never await a settings lock
        // while holding it, and recheck authority before releasing a page.
        let ledger = self.ledger.lock().await;
        let Ok(config) = self.rpc.config.state.try_lock() else {
            return unavailable();
        };
        if config.config.pointer("/agents/ownership").is_some()
            || config
                .config
                .pointer("/gateway/roles/definitions")
                .is_some()
        {
            return unavailable();
        }
        let selected = session_runtime_config_from_config(&config.config).store_path;
        let Ok(runtime) = self.rpc.sessions.runtime.try_lock() else {
            return unavailable();
        };
        if runtime.store_path != selected.as_deref().unwrap_or(SESSION_STORE_PATH) {
            return unavailable();
        }
        let Ok(rows) = self.rpc.sessions.entries.try_lock() else {
            return unavailable();
        };
        let response = filter.at(owner, &ledger, &runtime.store_path, &rows, now_ms());
        let Some(_admitted) = authority() else {
            return unavailable();
        };
        match response {
            Ok(page) => RpcDispatchOutcome::Handled(page),
            Err(error) => error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::cron_v4::tests::frame;

    fn view(method: &str, params: Value) -> Filter {
        Filter::decode(&frame(method, params)).unwrap()
    }
    const SESSION: &str = "agent:main:main";
    const OWNER: &str = "fixture-owner-private";
    const STORE: &str = "fixture-store-private";

    fn row() -> SessionEntry {
        let mut row = SessionEntry::new(SESSION);
        row.channel = Some("webchat".to_owned());
        assert!(session_files::live(&row, SESSION));
        row
    }
    fn begin(ledger: &mut Ledger, row: &SessionEntry, owner: &str, id: &str, at: u64) {
        let audit = ledger.audit.start(owner, STORE, at);
        let run = Run {
            key: row.key.clone(),
            session_id: row.session_id.clone(),
            tip_digest: None,
            fingerprint: [0; 32],
            owner: owner.to_owned(),
            status: Status::Running,
            cancel: None,
            audit,
        };
        assert!(ledger.runs.insert(id.to_owned(), run).is_none());
    }
    fn finish(ledger: &mut Ledger, id: &str, status: Status, at: u64, timeout: bool) {
        let run = ledger.runs.get_mut(id).unwrap();
        run.status = status;
        ledger.audit.finish(run, at, timeout);
    }
    #[test]
    fn stable_cursor_pairs_events_and_never_returns_identifiers_or_legacy_secrets() {
        let mut ledger = Ledger::default();
        let row = row();
        let id = "private-prompt-as-key";
        begin(&mut ledger, &row, OWNER, id, 20);
        begin(&mut ledger, &row, "different-owner", "other-run", 22);
        finish(&mut ledger, id, Status::Completed, 23, false);
        let mut rows = HashMap::from([(row.key.clone(), row.clone())]);
        let query = |p: Value| view("audit.activity.list", p);
        let first = query(json!({"limit":1}))
            .page(OWNER, &ledger, STORE, &rows)
            .unwrap();
        assert_eq!(first["events"][0]["sequence"], 2);
        assert_eq!(first["events"][0]["status"], "succeeded");
        assert_eq!(first["nextCursor"], "2");
        let reference = first["events"][0]["runId"].as_str().unwrap();
        for private in [
            id,
            OWNER,
            STORE,
            row.session_id.as_str(),
            "other-run",
            SESSION,
        ] {
            assert!(!first.to_string().contains(private));
        }
        begin(&mut ledger, &row, OWNER, "another-key", 25);
        let next = query(json!({"cursor":first["nextCursor"],"sessionKey":"main"}))
            .page(OWNER, &ledger, STORE, &rows)
            .unwrap();
        assert!(next.get("nextCursor").is_none());
        let started = &next["events"][0];
        assert_eq!(started["sequence"], 1);
        assert_eq!(started["status"], "started");
        assert_eq!(started["runId"], reference);
        let pair = query(json!({"runId":reference}))
            .page(OWNER, &ledger, STORE, &rows)
            .unwrap();
        assert_eq!(pair["events"].as_array().unwrap().len(), 2);
        let wrong = query(json!({"runId":reference}))
            .page("different-owner", &ledger, STORE, &rows)
            .unwrap();
        assert_eq!(wrong["events"], json!([]));
        assert_eq!(
            query(json!({"cursor":" 002 "}))
                .page(OWNER, &ledger, STORE, &rows)
                .unwrap(),
            next
        );
        assert_eq!(
            query(json!({}))
                .at(OWNER, &ledger, STORE, &rows, RETAIN + 26)
                .unwrap()["events"],
            json!([])
        );
        assert_eq!(
            query(json!({}))
                .at(OWNER, &ledger, STORE, &rows, RETAIN + 25)
                .unwrap()["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            query(json!({}))
                .page(OWNER, &ledger, "other-store", &rows)
                .unwrap()["events"],
            json!([])
        );
        rows.get_mut(SESSION).unwrap().session_id.push_str("-new");
        assert_eq!(
            query(json!({})).page(OWNER, &ledger, STORE, &rows).unwrap()["events"],
            json!([])
        );
        let p = query(json!({"cursor":"2"}));
        assert_eq!(
            p.page(OWNER, &ledger, STORE, &rows).unwrap()["events"],
            json!([])
        );
        rows.insert(SESSION.to_owned(), row);
        ledger.audit.disconnect(OWNER);
        assert!(query(json!({})).page(OWNER, &ledger, STORE, &rows).is_err());
    }

    #[test]
    fn correlated_terminal_outcomes_match_legacy_and_activity_schemas() {
        let mut ledger = Ledger::default();
        let row = row();
        let rows = HashMap::from([(row.key.clone(), row.clone())]);
        for (index, (id, status, timeout)) in [
            ("first", Status::Completed, false),
            ("second", Status::Failed, false),
            ("third", Status::Aborted, false),
            ("fourth", Status::Failed, true),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 2 * index as u64 + 500;
            begin(&mut ledger, &row, OWNER, id, at);
            finish(&mut ledger, id, status, at + 1, timeout);
            finish(&mut ledger, id, status, at + 2, timeout);
        }
        let query = json!({"kind":"agent_run","agentId":"main","limit":8});
        let list = view("audit.list", query.clone())
            .page(OWNER, &ledger, STORE, &rows)
            .unwrap();
        let activity = view("audit.activity.list", query.clone())
            .page(OWNER, &ledger, STORE, &rows)
            .unwrap();
        assert_eq!(list["events"].as_array().unwrap().len(), 8);
        assert!(list.get("nextCursor").is_none());
        for (i, code) in ["run_timed_out", "run_cancelled", "run_failed"]
            .iter()
            .enumerate()
        {
            let event = &list["events"][i * 2];
            assert_eq!(event["errorCode"], *code);
            assert_eq!(event["redaction"], "metadata_only");
            assert!(event.get("schemaVersion").is_none());
            assert_eq!(activity["events"][i * 2]["schemaVersion"], 1);
        }
        assert!(list["events"][6].get("errorCode").is_none());
        assert_eq!(list["events"][6]["status"], "succeeded");
        let limited = view(
            "audit.list",
            json!({"after":502,"before":504,"status":"failed"}),
        )
        .page(OWNER, &ledger, STORE, &rows)
        .unwrap();
        assert_eq!(limited["events"].as_array().unwrap().len(), 1);
        assert_eq!(limited["events"][0]["occurredAt"], 503);
        println!(
            "local-audit-projections:{}",
            json!({"params":query,"legacy":list,"activity":activity})
        );
    }
    #[test]
    fn logging_off_and_shared_configuration_exclude_new_observations() {
        assert!(collect(&json!({})));
        assert!(collect(&json!({"logging":{"audit":{"enabled":true}}})));
        assert!(!collect(&json!({"logging":{"audit":{"enabled":false}}})));
        assert!(!collect(&json!({"logging":{"audit":false}})));
        assert!(!collect(&json!({"logging":{"audit":{"enabled":"false"}}})));
        assert!(!collect(&json!({"agents":{"ownership":{}}})));
        assert!(!collect(&json!({"gateway":{"roles":{"definitions":{}}}})));
    }
    #[tokio::test]
    async fn connectionless_dispatch_rejects_both_private_projections() {
        let rpc = RpcDispatcher::new();
        for method in ["audit.list", "audit.activity.list"] {
            let req = frame(method, json!({}));
            assert!(matches!(
                rpc.handle_request(&req).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
    }

    #[test]
    fn cursors_and_filters_fail_closed() {
        for p in [
            json!({"kind":"message"}),
            json!({"kind":"tool_action"}),
            json!({"runId":""}),
            json!({"agentId":"other"}),
            json!({"cursor":"0"}),
            json!({"cursor":"+1"}),
            json!({"cursor":"9007199254740992"}),
            json!({"cursor":"-1"}),
            json!({"cursor":"1.5"}),
            json!({"limit":0}),
            json!({"limit":501}),
            json!({"limit":null}),
            json!({"direction":"inbound"}),
            json!({"cursor":1}),
            json!({"after":6,"before":5}),
            json!({"channel":"webchat"}),
            json!({"sessionKey":"agent:other:main"}),
            json!({"includeText":true}),
        ] {
            for endpoint in ["audit.list", "audit.activity.list"] {
                assert!(Filter::decode(&frame(endpoint, p.clone())).is_err());
            }
        }
    }
}
