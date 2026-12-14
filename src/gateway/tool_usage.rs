//! Offline tool-usage accounting. This module consumes only measurements
//! already present in the local session store. It never calls a tool,
//! changes a model inventory, contacts a provider, or returns result text.
use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const DAY: u64 = 86_400_000;
const HALF_LIFE: u64 = 14 * DAY;
const RETENTION: u64 = 90 * DAY;
const SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    tool_id: String,
    score: f64,
    updated_at: u64,
}

impl Row {
    // Mirror decayToolUsage and mergeToolUsage. In particular the time
    // anchor is the newest event, not the time the summary was requested.
    fn score_at(&self, at: u64) -> f64 {
        self.score * (-(at.saturating_sub(self.updated_at) as f64) / HALF_LIFE as f64).exp2()
    }
    fn add(&mut self, at: u64) {
        let newest = self.updated_at.max(at);
        self.score = self.score_at(newest) + (-((newest - at) as f64) / HALF_LIFE as f64).exp2();
        self.updated_at = newest;
    }
}

type Rows = BTreeMap<String, Row>;

fn observe(rows: &mut Rows, id: &str, at: u64) {
    rows.entry(id.to_owned())
        .and_modify(|row| row.add(at))
        .or_insert_with(|| Row {
            tool_id: id.to_owned(),
            score: 1.0,
            updated_at: at,
        });
}

fn top(rows: &Rows, at: u64, limit: usize) -> Vec<Row> {
    let mut ranked = rows
        .values()
        .filter(|row| at.saturating_sub(row.updated_at) <= RETENTION)
        .map(|row| Row {
            score: row.score_at(at),
            ..row.clone()
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.tool_id.cmp(&b.tool_id))
    });
    ranked.truncate(limit);
    ranked
}

fn fingerprint(key: &str, session: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(json!(["usage-owner-v1", key, session]).to_string())
    )
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Completion {
    Success,
    Failed,
    Cancelled,
    Pending,
    Unknown,
}

fn details(value: &Value) -> Completion {
    let status = value
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if value.get("timedOut") == Some(&Value::Bool(true)) {
        return Completion::Failed;
    }
    if matches!(
        status.as_str(),
        "aborted" | "cancelled" | "canceled" | "killed"
    ) {
        return Completion::Cancelled;
    }
    if ["ok", "success"]
        .iter()
        .any(|key| value.get(*key) == Some(&Value::Bool(false)))
        || value.get("isError") == Some(&Value::Bool(true))
        || value
            .get("error")
            .is_some_and(|v| !v.is_null() && v != false && v != "")
        || value
            .get("exitCode")
            .and_then(Value::as_f64)
            .is_some_and(|n| n != 0.0)
        || matches!(
            status.as_str(),
            "error"
                | "failed"
                | "failure"
                | "timeout"
                | "timed_out"
                | "blocked"
                | "denied"
                | "forbidden"
                | "unavailable"
                | "approval-unavailable"
                | "disabled"
                | "invalid"
        )
    {
        return Completion::Failed;
    }
    if matches!(
        status.as_str(),
        "running" | "started" | "queued" | "pending" | "approval-pending" | "skipped" | "waiting"
    ) {
        return Completion::Pending;
    }
    Completion::Success
}

fn classify(payload: &Value) -> Completion {
    // A recorded event is not itself proof of success. Inspect the small
    // runtime envelope, never parse or retain a transcript string.
    match payload.get("ok").and_then(Value::as_bool) {
        Some(false) => Completion::Failed,
        Some(true) => {
            let Some(body) = payload.get("result").filter(|body| !body.is_null()) else {
                return Completion::Unknown;
            };
            let state = details(body);
            if state != Completion::Success {
                return state;
            }
            body.get("details").map_or(state, details)
        }
        None => Completion::Unknown,
    }
}

/// A passive marker attached *after* an existing runtime call. Not an RPC
/// input. Old session files lack these markers and remain readable.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Observation {
    owner: String,
    call: String,
    result: Completion,
}

impl Observation {
    pub(super) fn completed(id: &str, payload: &Value) -> Self {
        Self {
            owner: String::new(),
            call: format!("{:x}", Sha256::digest(id.as_bytes())),
            result: classify(payload),
        }
    }
    pub(super) fn bind(mut self, row: &SessionEntry) -> Self {
        self.owner = fingerprint(&row.key, &row.session_id);
        self
    }
}

pub(super) fn hex64(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn catalog_id(name: &str) -> Option<String> {
    // No inferred MCP identities, dynamic plugins or wrapper expansions.
    // A result alone does not disambiguate a command wrapper.
    if name == "exec"
        || !TOOLS_CATALOG_CORE_ENTRIES
            .iter()
            .any(|item| item.id == name)
    {
        return None;
    }
    Some(format!("openclaw:core:{name}"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Window {
    since: u64,
    before: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct State {
    generation: u64,
    live_since: Option<u64>,
    imported_windows: Vec<Window>,
    last_import_at: Option<u64>,
    rows: Rows,
}
impl State {
    pub(super) fn is_empty(&self) -> bool {
        self.generation == 0
            && self.live_since.is_none()
            && self.imported_windows.is_empty()
            && self.last_import_at.is_none()
            && self.rows.is_empty()
    }
    pub(super) fn validate(&self) -> Result<(), SessionRegistryError> {
        let latest = self.last_import_at.unwrap_or_default();
        let valid = self.generation <= SAFE_INTEGER
            && latest <= SAFE_INTEGER
            && self.live_since.is_none_or(|n| {
                n > 0 && n <= SAFE_INTEGER && self.last_import_at.is_none_or(|last| n <= last)
            })
            && self.last_import_at.is_none_or(|at| at > 0)
            && self.last_import_at == self.imported_windows.last().map(|w| w.before)
            && (self.generation > 0) == self.live_since.is_some()
            && self.imported_windows.len() <= 92
            && self.rows.len() <= TOOLS_CATALOG_CORE_ENTRIES.len()
            && self.rows.iter().all(|(id, row)| {
                row.tool_id == *id
                    && row.updated_at < latest
                    && self
                        .imported_windows
                        .iter()
                        .any(|w| (w.since..w.before).contains(&row.updated_at))
                    && row.score.is_finite()
                    && row.score > 0.0
                    && row.score <= SAFE_INTEGER as f64
                    && id
                        .strip_prefix("openclaw:core:")
                        .and_then(catalog_id)
                        .as_ref()
                        == Some(id)
            })
            && self.imported_windows.iter().all(|w| {
                w.since < w.before
                    && w.before <= latest
                    && w.since >= latest.saturating_sub(RETENTION)
            })
            && self
                .imported_windows
                .windows(2)
                .all(|w| w[0].before < w[1].since);
        if valid {
            Ok(())
        } else {
            Err(SessionRegistryError::Invalid(
                "invalid local usage index".into(),
            ))
        }
    }
    fn apply(&mut self, rows: &Rows, since: u64, now: u64) {
        let floor = now.saturating_sub(RETENTION);
        self.rows.retain(|_, r| r.updated_at >= floor);
        for (id, row) in rows {
            self.rows
                .entry(id.clone())
                .and_modify(|old| {
                    let newest = old.updated_at.max(row.updated_at);
                    old.score = old.score_at(newest) + row.score_at(newest);
                    old.updated_at = newest;
                })
                .or_insert_with(|| row.clone());
        }
        let mut windows = std::mem::take(&mut self.imported_windows);
        windows.push(Window { since, before: now });
        windows.sort_unstable_by_key(|w| w.since);
        for mut window in windows {
            window.since = window.since.max(floor);
            if window.since >= window.before {
                continue;
            }
            if let Some(last) = self.imported_windows.last_mut() {
                if last.before >= window.since {
                    last.before = last.before.max(window.before);
                    continue;
                }
            }
            self.imported_windows.push(window);
        }
        self.last_import_at = Some(now);
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Excluded {
    errors: u32,
    cancelled: u32,
    pending: u32,
    incognito: u32,
    not_executed: u32,
    wrappers: u32,
    unknown_tools: u32,
    duplicates: u32,
    outside_window: u32,
    inherited: u32,
    recorded_live: u32,
    unknown_runs: u32,
    unknown_outcomes: u32,
}
#[derive(Default)]
struct Scan {
    rows: Rows,
    scanned: u32,
    success: u32,
    excluded: Excluded,
}

type Checked<T> = Result<T, RpcDispatchOutcome>;
fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("unsupported local usage request")
}
fn unavailable() -> RpcDispatchOutcome {
    RpcDispatchOutcome::internal_error("local usage not available")
}

fn owned(row: &SessionEntry, key: &str) -> bool {
    session_ops::local_key(key, DEFAULT_AGENT_ID) && session_files::live(row, key)
}
fn scan(
    state: &State,
    entries: &HashMap<String, SessionEntry>,
    since: u64,
    before: u64,
) -> Checked<Scan> {
    if entries.len() > 4096 {
        return Err(unavailable());
    }
    let mut report = Scan::default();
    for row in entries.values().filter(|row| owned(row, &row.key)) {
        let owner = fingerprint(&row.key, &row.session_id);
        let mut calls = HashSet::new();
        for event in &row.history {
            if report.scanned >= 32_768 {
                return Err(unavailable());
            }
            report.scanned += 1;
            if !matches!(event.kind, SessionHistoryKind::Send) {
                continue;
            }
            let Some(name) = event
                .source
                .as_deref()
                .and_then(|s| s.strip_prefix("agent.tool."))
            else {
                continue;
            };
            let x = &mut report.excluded;
            let Some(fact) = &event.usage else {
                // Legacy text can be truncated, client-authored or inherited.
                // Do not infer a successful call from text or a source label.
                x.unknown_outcomes += 1;
                continue;
            };
            if fact.owner != owner {
                x.inherited += 1;
                continue;
            }
            if !hex64(&fact.call) || event.request_id.as_deref().is_none_or(str::is_empty) {
                x.unknown_runs += 1;
                continue;
            }
            match fact.result {
                Completion::Failed => {
                    x.errors += 1;
                    continue;
                }
                Completion::Pending => {
                    x.pending += 1;
                    continue;
                }
                Completion::Cancelled => {
                    x.cancelled += 1;
                    continue;
                }
                Completion::Unknown => {
                    x.unknown_outcomes += 1;
                    continue;
                }
                Completion::Success => {}
            }
            if matches!(
                name,
                "dispatch_action" | "tool_search" | "tool_describe" | "code_mode" | "mcp_exec"
            ) {
                x.wrappers += 1;
                continue;
            }
            let Some(id) = catalog_id(name) else {
                x.unknown_tools += 1;
                continue;
            };
            // Deduplicate before subtracting committed windows. A replay of a
            // covered call with a later timestamp is not another completion.
            if !calls.insert(&fact.call) {
                x.duplicates += 1;
                continue;
            }
            let at = event.at_ms;
            if at < since
                || at >= before
                || state
                    .imported_windows
                    .iter()
                    .any(|w| (w.since..w.before).contains(&at))
            {
                x.outside_window += 1;
                continue;
            }
            observe(&mut report.rows, &id, at);
            report.success += 1;
        }
    }
    Ok(report)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Read {
    agent_id: Option<String>,
    limit: Option<usize>,
    session_key: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Import {
    agent_id: Option<String>,
    since_days: Option<u64>,
    dry_run: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Reset {
    agent_id: Option<String>,
}

enum Operation {
    Status(usize, Option<String>),
    Import(u64, bool),
    Reset,
}

fn decode(req: &RpcRequestFrame) -> Checked<Operation> {
    let (agent, op) = match normalize(&req.method).as_str() {
        "toolusage.status" => {
            let params: Read = session_ops::parse(req)?;
            let limit = params.limit.unwrap_or(20);
            if !(1..=100).contains(&limit) {
                return Err(invalid());
            }
            (
                params.agent_id,
                Operation::Status(limit, params.session_key),
            )
        }
        "toolusage.import" => {
            let params: Import = session_ops::parse(req)?;
            let days = params.since_days.unwrap_or(90);
            if !(1..=90).contains(&days) {
                return Err(invalid());
            }
            (
                params.agent_id,
                Operation::Import(days, params.dry_run.unwrap_or(false)),
            )
        }
        "toolusage.reset" => {
            let params: Reset = session_ops::parse(req)?;
            (params.agent_id, Operation::Reset)
        }
        _ => return Err(invalid()),
    };
    if agent.as_deref().is_some_and(|id| id != DEFAULT_AGENT_ID) {
        return Err(invalid());
    }
    Ok(op)
}

fn apply(
    op: Operation,
    state: &State,
    entries: &HashMap<String, SessionEntry>,
    at: u64,
) -> Checked<(Value, Option<State>)> {
    if at == 0 || at > SAFE_INTEGER {
        return Err(unavailable());
    }
    let agent = DEFAULT_AGENT_ID;
    match op {
        Operation::Status(limit, key) => {
            let row_count = state
                .rows
                .values()
                .filter(|row| at.saturating_sub(row.updated_at) <= RETENTION)
                .count();
            let mut result = json!({
                "agentId":agent,"enabled":false,"now":at,"rowCount":row_count,
                "halfLifeDays":HALF_LIFE/DAY,"retentionDays":RETENTION/DAY,
                "lastImportAt":state.last_import_at,"top":top(&state.rows,at,limit)
            });
            if let Some(key) = key {
                let canonical = canonicalize_session_key(&key);
                if key.len() > 512
                    || key.trim() != key
                    || (key != "main" && key != canonical)
                    || !entries
                        .get(&canonical)
                        .is_some_and(|s| owned(s, &canonical))
                {
                    return Err(invalid());
                }
                // The native runtime has no ranked prompt capture. A caller
                // may supply a real session, but no snapshot is invented.
                result["sessionKey"] = json!(key);
            }
            Ok((result, None))
        }
        Operation::Reset => {
            let generation = state
                .generation
                .checked_add(1)
                .filter(|n| *n <= SAFE_INTEGER)
                .ok_or_else(unavailable)?;
            let next = State {
                generation,
                live_since: Some(at),
                ..State::default()
            };
            Ok((
                json!({"agentId":agent,"reset":true,"generation":generation,"liveSince":at,
                "importedWindows":[],"lastImportAt":null}),
                Some(next),
            ))
        }
        Operation::Import(days, dry_run) => {
            if state.last_import_at.is_some_and(|prior| prior > at)
                || state.live_since.is_some_and(|t| t > at)
            {
                return Err(unavailable());
            }
            let since = at.saturating_sub(days * DAY);
            let scanned = scan(state, entries, since, at)?;
            let next = (!dry_run).then(|| {
                let mut next = state.clone();
                next.apply(&scanned.rows, since, at);
                next
            });
            let response = json!({
                "agentId":agent,"successfulCalls":scanned.success,"scannedEvents":scanned.scanned,
                "coldEvents":0,"excluded":scanned.excluded,"dryRun":dry_run,"applied":!dry_run,
                "since":since,"before":at,"lastImportAt":next.as_ref().unwrap_or(state).last_import_at,
                "rowCount":scanned.rows.len(),"top":top(&scanned.rows,at,20)
            });
            Ok((response, next))
        }
    }
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        normalize(name).as_str(),
        "toolusage.status" | "toolusage.import" | "toolusage.reset"
    )
}

impl RpcDispatcher {
    pub(crate) async fn tool_usage<T>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        authority: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        match self.usage_action(req, principal, authority).await {
            Ok(value) => RpcDispatchOutcome::Handled(value),
            Err(error) => error,
        }
    }
    async fn usage_action<T>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        authority: impl FnOnce() -> Option<T>,
    ) -> Checked<Value> {
        if !principal.is_some_and(|p| p.admin && hex64(&p.verified_key_id)) {
            return Err(invalid());
        }
        let op = decode(req)?;
        let config = self.config.state.lock().await;
        let cfg = &config.config;
        // This index belongs to a single, local agent and does not grant
        // access to shared state or enable model-side ranking.
        if cfg.pointer("/agents/ownership").is_some()
            || cfg.pointer("/gateway/roles/definitions").is_some()
            || cfg
                .pointer("/agents/defaults/experimental/usageRankedToolIndex")
                .is_some_and(|v| v != false)
            || !agent_state_from_config(cfg)
                .entries
                .contains_key(DEFAULT_AGENT_ID)
        {
            return Err(unavailable());
        }
        let mut runtime = self.sessions.runtime.lock().await;
        let selected = session_runtime_config_from_config(cfg).store_path;
        if runtime.store_path != selected.as_deref().unwrap_or(SESSION_STORE_PATH) {
            // Never load or switch a session store as a side effect of a read.
            return Err(unavailable());
        }
        let entries = self.sessions.entries.lock().await;
        let (response, changed) = apply(op, &runtime.usage, &entries, now_ms())?;
        let _admission = authority().ok_or_else(unavailable)?;
        if let Some(next) = changed {
            next.validate().map_err(|_| unavailable())?;
            if !session_store_path_is_memory(&runtime.store_path) {
                let snapshot = entries.values().cloned().collect::<Vec<_>>();
                persist_session_store_disk_state(
                    &runtime.store_path,
                    &snapshot,
                    &runtime.groups,
                    &next,
                    &runtime.installed,
                )
                .map_err(|_| unavailable())?;
            }
            runtime.usage = next;
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decay_is_order_independent_and_presentation_does_not_move_the_anchor() {
        let id = "openclaw:core:read";
        let other = "openclaw:core:write";
        let now = 200 * DAY;
        let mut late_first = Rows::new();
        let mut early_first = Rows::new();
        for at in [now - HALF_LIFE, now] {
            observe(&mut early_first, id, at);
        }
        for at in [now, now - HALF_LIFE] {
            observe(&mut late_first, id, at);
        }
        assert_eq!(late_first[id].updated_at, now);
        assert_eq!(early_first[id].updated_at, now);
        assert_eq!(early_first[id].score, late_first[id].score);
        assert_eq!(late_first[id].score_at(now - HALF_LIFE), 1.5);
        assert_eq!(late_first[id].score_at(now + HALF_LIFE), 0.75);
        observe(&mut late_first, other, now);
        let page = top(&late_first, now + HALF_LIFE, 1);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].tool_id, id);
        assert_eq!(page[0].updated_at, now);
        assert_eq!(page[0].score, 0.75);
        assert_eq!(late_first[id].score, 1.5);
        assert!(top(&late_first, now + RETENTION + 1, 20).is_empty());
        println!(
            "offline-tool-usage-decay:{}",
            json!({"id":id,"samples":[now,now-HALF_LIFE],"at":now+HALF_LIFE,"row":page[0]})
        );
    }

    fn sample(key: &str, at: u64, name: &str, request: &str, payload: &Value) -> SessionEntry {
        let mut row = SessionEntry::new(key);
        row.channel = Some("webchat".into());
        let receipt = Observation::completed(request, payload).bind(&row);
        row.push_history(SessionHistoryEvent {
            usage: Some(receipt),
            at_ms: at,
            kind: SessionHistoryKind::Send,
            request_id: Some("run-fixture".into()),
            text: Some("not consumed".into()),
            source: Some(format!("agent.tool.{name}")),
            channel: Some("webchat".into()),
            action: None,
            command: None,
            risk_score: None,
            to: None,
            account_id: None,
            thread_id: None,
            reply_back: None,
        });
        row
    }
    #[test]
    fn import_requires_a_bound_observation_and_never_infers_success_from_text() {
        let at = 200 * DAY;
        let payload = json!({"ok":true,"result":{"status":"completed"}});
        let mut row = sample("agent:main:main", at - 1, "read", "first", &payload);
        assert!(session_files::live(&row, "agent:main:main"));
        let current = row.history.back().unwrap().clone();
        let mut legacy = current.clone();
        legacy.usage = None;
        legacy.text = Some(payload.to_string());
        row.push_history(legacy);
        let mut inherited = current.clone();
        inherited.usage.as_mut().unwrap().owner = "different-session".into();
        row.push_history(inherited);
        row.push_history(current.clone());
        for (name, result) in [
            ("errors", json!({"ok":false})),
            (
                "cancelled",
                json!({"ok":true,"result":{"details":{"status":"cancelled"}}}),
            ),
            (
                "pending",
                json!({"ok":true,"result":{"status":"approval-pending"}}),
            ),
            ("missing", json!({"ok":true})),
        ] {
            let mut e = current.clone();
            e.usage = Some(Observation::completed(name, &result).bind(&row));
            row.push_history(e);
        }
        let mut boundary = current;
        boundary.at_ms = at;
        boundary.usage = Some(Observation::completed("late", &payload).bind(&row));
        row.push_history(boundary);
        let records = HashMap::from([(row.key.clone(), row)]);
        let state = State::default();
        let (dry, next) = apply(Operation::Import(1, true), &state, &records, at).unwrap();
        assert!(next.is_none());
        assert_eq!(dry["successfulCalls"], 1);
        assert_eq!(dry["excluded"]["unknownOutcomes"], 2);
        for code in [
            "errors",
            "pending",
            "duplicates",
            "cancelled",
            "inherited",
            "outsideWindow",
        ] {
            assert_eq!(dry["excluded"][code], 1, "{code}");
        }
        assert!(!dry.to_string().contains("not consumed"));
        let (_, next) = apply(Operation::Import(1, false), &state, &records, at).unwrap();
        let next = next.unwrap();
        let (fresh, last) = apply(Operation::Import(1, false), &next, &records, at + 1).unwrap();
        assert_eq!(fresh["successfulCalls"], 1);
        let last = last.unwrap();
        assert_eq!(
            last.imported_windows,
            vec![Window {
                since: at - DAY,
                before: at + 1
            }]
        );
        assert!(last.validate().is_ok());
        let (again, _) = apply(Operation::Import(90, true), &last, &records, at + 1).unwrap();
        assert_eq!(again["successfulCalls"], 0);
        let (before, _) = apply(Operation::Status(1, None), &last, &records, at + 1).unwrap();
        assert_eq!(before["rowCount"], 1);
        let (reset, empty) = apply(Operation::Reset, &last, &records, at + 1).unwrap();
        assert_eq!(reset["generation"], 1);
        let empty = empty.unwrap();
        assert!(empty.rows.is_empty() && empty.imported_windows.is_empty());
        assert_eq!(records["agent:main:main"].history.len(), 9);
    }

    #[test]
    fn adjacent_windows_merge_but_do_not_cover_gaps_or_extend_retention() {
        let mut s = State::default();
        let rows = Rows::new();
        s.apply(&rows, DAY, 2 * DAY);
        s.apply(&rows, 4 * DAY, 5 * DAY);
        assert_eq!(s.imported_windows.len(), 2);
        s.apply(&rows, 2 * DAY, 6 * DAY);
        assert_eq!(
            s.imported_windows,
            vec![Window {
                since: DAY,
                before: 6 * DAY
            }]
        );
        s.apply(&rows, 93 * DAY, 94 * DAY);
        assert_eq!(s.imported_windows[0].since, 4 * DAY);
        s.apply(&rows, 100 * DAY, 101 * DAY);
        assert_eq!(s.imported_windows.len(), 2);
        assert_eq!(s.imported_windows[0].since, 93 * DAY);
        s.imported_windows[1].since = 92 * DAY;
        assert!(s.validate().is_err());
    }

    #[test]
    fn disk_accepts_legacy_files_and_rejects_invalid_measurements() {
        let old: SessionStoreDiskState =
            serde_json::from_value(json!({"entries":[],"version":1})).unwrap();
        assert!(old.usage.is_empty());
        assert!(serde_json::to_value(&old)
            .unwrap()
            .get("toolUsage")
            .is_none());
        let mut next = State::default();
        let mut rows = Rows::new();
        observe(&mut rows, "openclaw:core:read", DAY + 1);
        next.apply(&rows, DAY, 2 * DAY);
        let bytes = serde_json::to_vec(&next).unwrap();
        let mut copy: State = serde_json::from_slice(&bytes).unwrap();
        assert!(copy.validate().is_ok());
        copy.rows.values_mut().next().unwrap().score = -1.0;
        assert!(copy.validate().is_err());
    }
    #[tokio::test]
    async fn usage_requires_signed_authority_and_does_not_change_live_rankings() {
        use crate::gateway::cron_v4::tests::frame;
        let rpc = RpcDispatcher::new();
        let signed = session_feedback::Principal {
            verified_key_id: "a".repeat(64),
            admin: true,
            writer: false,
        };
        let actor = session_feedback::Principal {
            verified_key_id: "a".repeat(64),
            admin: false,
            writer: true,
        };
        for method in ["toolUsage.status", "toolUsage.reset", "toolUsage.import"] {
            let request = frame(method, json!({}));
            for who in [None, Some(&actor)] {
                assert!(matches!(
                    rpc.tool_usage(&request, who, || Some(())).await,
                    RpcDispatchOutcome::Error { .. }
                ));
            }
            assert!(matches!(
                rpc.tool_usage(&request, Some(&signed), || None::<()>).await,
                RpcDispatchOutcome::Error { .. }
            ));
            assert!(matches!(
                rpc.handle_request(&request).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        assert!(rpc.sessions.runtime.lock().await.usage.is_empty());
    }

    #[tokio::test]
    async fn only_the_derived_index_changes_and_commits_are_local_to_one_store() {
        use crate::gateway::cron_v4::tests::frame;
        use crate::gateway::tests::patch_config;
        let dir = std::env::temp_dir().join(format!("usage-index-{}", next_session_id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("usage-test.json");
        let cfg = json!({"session":{"storePath":path}});
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, cfg.clone()).await;
        rpc.sync_session_runtime_from_config().await.unwrap();
        let principal = session_feedback::Principal {
            verified_key_id: "a".repeat(64),
            admin: true,
            writer: true,
        };
        async fn use_rpc(
            rpc: &RpcDispatcher,
            p: &session_feedback::Principal,
            name: &str,
            input: Value,
        ) -> Value {
            let req = frame(name, input);
            match rpc.tool_usage(&req, Some(p), || Some(())).await {
                RpcDispatchOutcome::Handled(v) => v,
                e => panic!("failed {name}: {e:?}"),
            }
        }
        let payload = json!({"ok":true,"result":{"details":{"status":"completed"}}});
        let stored = sample(
            "agent:main:main",
            now_ms() - 100,
            "read",
            "id-one",
            &payload,
        );
        let key = stored.key.clone();
        rpc.sessions
            .entries
            .lock()
            .await
            .insert(key.clone(), stored);
        rpc.sessions.persist_entries_snapshot().await;
        let before = std::fs::read(&path).unwrap();
        let import = frame("toolUsage.import", json!({}));
        assert!(matches!(
            rpc.tool_usage(&import, Some(&principal), || None::<()>)
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
        let dry = use_rpc(&rpc, &principal, "toolUsage.import", json!({"dryRun":true})).await;
        assert_eq!(dry["successfulCalls"], 1);
        assert_eq!(dry["applied"], false);
        assert!(dry["lastImportAt"].is_null());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let actual = use_rpc(&rpc, &principal, "toolUsage.import", json!({})).await;
        assert_eq!(actual["applied"], true);
        let repeat = use_rpc(&rpc, &principal, "toolUsage.import", json!({})).await;
        assert_eq!(repeat["successfulCalls"], 0);
        rpc.sessions.persist_entries_snapshot().await;
        let reopened = RpcDispatcher::new();
        patch_config(&reopened, cfg).await;
        reopened.sync_session_runtime_from_config().await.unwrap();
        let review = use_rpc(
            &reopened,
            &principal,
            "toolUsage.status",
            json!({"sessionKey":"main","limit":1}),
        )
        .await;
        assert_eq!(review["rowCount"], 1);
        assert_eq!(review["top"][0]["toolId"], "openclaw:core:read");
        assert!(!review.to_string().contains("id-one"));
        let reset = use_rpc(&reopened, &principal, "toolUsage.reset", json!({})).await;
        assert_eq!(reset["generation"], 1);
        let stored = load_session_store_disk_state(path.to_str().unwrap()).unwrap();
        assert!(stored.usage.rows.is_empty());
        assert_eq!(stored.entries[0].history.len(), 1);
        let raw: Value = serde_json::from_slice(&before).unwrap();
        assert_eq!(
            raw["entries"],
            serde_json::to_value(&stored).unwrap()["entries"]
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn invalid_windows_ids_and_extra_filters_are_not_silently_ignored() {
        use crate::gateway::cron_v4::tests::frame;
        for (method, input) in [
            ("toolUsage.reset", json!({"agentId":"other"})),
            ("toolUsage.reset", json!({"all":true})),
            ("toolUsage.import", json!({"sinceDays":0})),
            ("toolUsage.import", json!({"sinceDays":91})),
            ("toolUsage.import", json!({"sinceDays":null})),
            ("toolUsage.status", json!({"limit":101})),
            ("toolUsage.status", json!({"limit":0})),
            ("toolUsage.status", json!({"agentId":"main","rank":true})),
        ] {
            assert!(decode(&frame(method, input)).is_err());
        }
        println!(
            "usage-methods-fixture:{}",
            json!([
                {"method":"toolUsage.import","params":{"dryRun":true,"sinceDays":90}},
                {"method":"toolUsage.status","params":{"sessionKey":"main","limit":1}},
                {"method":"toolUsage.reset","params":{"agentId":"main"}}
            ])
        );
    }

    #[test]
    fn duplicate_call_is_not_credited_again_across_imports() {
        let now = 200 * DAY;
        let mut row = sample(
            "agent:main:main",
            now - 1,
            "read",
            "original",
            &json!({"ok":true,"result":{}}),
        );
        let records = HashMap::from([(row.key.clone(), row.clone())]);
        let (_, next) = apply(
            Operation::Import(1, false),
            &State::default(),
            &records,
            now,
        )
        .unwrap();
        let mut duplicate = row.history.back().unwrap().clone();
        duplicate.at_ms = now + 1;
        row.push_history(duplicate);
        let records = HashMap::from([(row.key.clone(), row)]);
        let (report, _) = apply(
            Operation::Import(1, true),
            &next.unwrap(),
            &records,
            now + 2,
        )
        .unwrap();
        assert_eq!(report["successfulCalls"], 0);
        assert_eq!(report["excluded"]["duplicates"], 1);
        assert_eq!(report["excluded"]["outsideWindow"], 1);
    }

    #[tokio::test]
    async fn stored_success_requires_runtime_marker_and_never_exposes_measurement_ids() {
        let rpc = RpcDispatcher::new();
        let session = "agent:main:main";
        assert!(session_store_path_is_memory(
            &rpc.sessions.runtime.lock().await.store_path
        ));
        // The text, source, request tag and timestamps on both entries may
        // be indistinguishable. Only the runtime can attach the observation.
        let payload = json!({"ok":true,"result":{"details":{"status":"completed"},"message":"private-fixture"}});
        let ordinary = || SessionSend {
            session_key: session.to_owned(),
            request_id: Some("fixture-turn-tag".to_owned()),
            message: Some(payload.to_string()),
            command: None,
            source: "agent.tool.read".to_owned(),
            channel: Some("webchat".to_owned()),
            to: None,
            account_id: None,
            thread_id: None,
            reply_back: None,
        };
        let fact = Observation::completed("fixture-turn-tag:3:4", &payload);
        let hashed_call = fact.call.clone();
        rpc.sessions.record_send(ordinary()).await;
        let (_, visible) = rpc
            .sessions
            .record_observation(ordinary(), Some(fact))
            .await;
        let external = serde_json::to_string(&visible).unwrap();
        assert!(!external.contains(&hashed_call));
        assert!(!external.contains("fixture-turn-tag:3:4"));
        let entries = rpc.sessions.entries.lock().await;
        let row = entries.get(session).unwrap();
        assert_eq!(row.history.len(), 2);
        assert!(row.history.front().unwrap().usage.is_none());
        let observation = row.history.back().unwrap().usage.as_ref().unwrap();
        assert_eq!(observation.call, hashed_call);
        assert_eq!(observation.owner, fingerprint(session, &row.session_id));
        let now = now_ms() + 1;
        let (report, changed) =
            apply(Operation::Import(1, true), &State::default(), &entries, now).unwrap();
        assert_eq!(report["successfulCalls"], 1);
        assert_eq!(report["excluded"]["unknownOutcomes"], 1);
        assert_eq!(report["top"][0]["toolId"], "openclaw:core:read");
        assert!(changed.is_none());
        let rendered = report.to_string();
        assert!(!rendered.contains(&hashed_call));
        assert!(!rendered.contains("private-fixture"));
        assert!(!rendered.contains("fixture-turn-tag"));
        assert!(!rendered.contains(&row.session_id));
    }

    #[test]
    fn incremental_import_matches_unsorted_events_without_rounding_scores() {
        let id = "openclaw:core:read";
        let now = 200 * DAY;
        let mut cases = Vec::new();
        let mut state = 38_241_923_u64;
        for lane in 0..32 {
            let mut all = Rows::new();
            let mut first = Rows::new();
            let mut second = Rows::new();
            let mut samples = Vec::new();
            for _ in 0..9 {
                // A reproducible, non-chronological range of event ages,
                // including fractional days. This is a test stream, not
                // a source of credentials or random identifiers.
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let ts = now - 1 - (state % RETENTION);
                samples.push(ts);
                observe(&mut all, id, ts);
                if ts < now - 37 * DAY {
                    observe(&mut first, id, ts);
                } else {
                    observe(&mut second, id, ts);
                }
            }
            let mut saved = State::default();
            saved.apply(&first, now - RETENTION, now - 37 * DAY);
            saved.apply(&second, now - 37 * DAY, now);
            saved.validate().unwrap();
            let row = top(&saved.rows, now, 1).remove(0);
            assert_eq!(row.updated_at, all[id].updated_at);
            assert!((row.score - all[id].score_at(now)).abs() < 1e-13);
            cases.push(json!({"lane":lane,"samples":samples,"row":row}));
        }
        println!(
            "offline-usage-grid:{}",
            json!({"at":now,"id":id,"cases":cases})
        );
    }

    #[test]
    fn invalid_disk_coverage_cannot_supply_real_or_missing_samples() {
        let mut s = State::default();
        let mut rows = Rows::new();
        observe(&mut rows, "openclaw:core:read", DAY + 1);
        s.apply(&rows, DAY, 2 * DAY);
        assert!(s.validate().is_ok());
        let mut bad = s.clone();
        bad.imported_windows.clear();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.imported_windows[0].since = DAY + 2;
        assert!(bad.validate().is_err());
        s.last_import_at = Some(2 * DAY + 1);
        assert!(s.validate().is_err());
    }
}
