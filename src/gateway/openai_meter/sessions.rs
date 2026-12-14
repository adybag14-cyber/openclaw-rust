//! Scope only retained, current local sessions. Authentication stays at
//! the gateway. Never synthesize token counts from moderation events.
use super::*;
use sha2::{Digest, Sha256};
mod overview;
use overview::{Calendar, Report};
use std::cmp::Ordering;

pub(in crate::gateway) struct Scope {
    pub(super) agent: String,
    pub(super) tag: [u8; 32],
}

fn tag(key: &str, id: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update((key.len() as u64).to_le_bytes());
    h.update(key.as_bytes());
    h.update(id.as_bytes());
    h.finalize().into()
}

impl Scope {
    pub(in crate::gateway) async fn capture(
        registry: &SessionRegistry,
        key: &str,
    ) -> Result<Self, String> {
        let entries = registry.entries.lock().await;
        let session = entries.get(key).ok_or("session unavailable")?;
        Ok(Self {
            agent: session
                .agent_id
                .as_deref()
                .unwrap_or(DEFAULT_AGENT_ID)
                .to_ascii_lowercase(),
            tag: tag(&session.key, &session.session_id),
        })
    }
    #[cfg(test)]
    pub(in crate::gateway) fn test() -> Self {
        Self {
            agent: "main".into(),
            tag: tag("fixture", "one"),
        }
    }
}

#[derive(Default)]
struct Bill {
    totals: Totals,
    daily: BTreeMap<i64, Totals>,
    daily_models: BTreeMap<(i64, String), Totals>,
    calendar: Calendar,
    models: BTreeMap<String, Totals>,
    // Break attribution ties by encounter order, not by lexical model ID.
    order: Vec<String>,
}

impl Bill {
    fn record(&mut self, e: &Entry) {
        self.totals.add(&e.value);
        self.calendar.record(e.at_ms, &e.value);
        self.daily
            .entry((e.at_ms / 86_400_000) as i64)
            .or_default()
            .add(&e.value);
        self.daily_models
            .entry(((e.at_ms / 86_400_000) as i64, e.model.clone()))
            .or_default()
            .add(&e.value);
        if !self.models.contains_key(&e.model) {
            self.order.push(e.model.clone());
        }
        self.models
            .entry(e.model.clone())
            .or_default()
            .add(&e.value);
    }
    fn add(&mut self, other: &Self) {
        self.totals.add(&other.totals);
        for (day, value) in &other.daily {
            self.daily.entry(*day).or_default().add(value);
        }
        for (model, value) in &other.models {
            self.models.entry(model.clone()).or_default().add(value);
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Params {
    #[serde(alias = "sessionKey", alias = "session_key")]
    key: Option<String>,
    agent_id: Option<String>,
    agent_scope: Option<String>,
    #[serde(alias = "start_date")]
    start_date: Option<String>,
    #[serde(alias = "end_date")]
    end_date: Option<String>,
    mode: Option<String>,
    range: Option<String>,
    selected_days: Option<Vec<String>>,
    selected_hours: Option<Vec<u8>>,
    selected_sessions: Option<Vec<String>>,
    recent_keys: Option<Vec<String>>,
    projection: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    query: Option<String>,
    sort: Option<String>,
    sort_direction: Option<String>,
    group_by: Option<String>,
    include_historical: Option<bool>,
    #[serde(alias = "include_context_weight")]
    include_context_weight: Option<bool>,
}

struct Filter {
    key: Option<String>,
    agent: Option<String>,
    window: UsageWindow,
    selected_days: HashSet<i64>,
    selected_hours: HashSet<u8>,
    selected_sessions: HashSet<String>,
    selected_order: Vec<String>,
    recent: Option<Vec<String>>,
    overview: bool,
    query: overview::Query,
    offset: usize,
    limit: usize,
    ascending: bool,
    sort: String,
    weight: bool,
}

impl Filter {
    fn parse(p: Params) -> Result<Self, &'static str> {
        let bad = "invalid or unsupported sessions.usage selection";
        let overview = p.projection.is_some()
            || p.recent_keys.is_some()
            || p.sort.is_some()
            || p.sort_direction.is_some()
            || p.offset.is_some()
            || p.query.is_some()
            || p.selected_days.is_some()
            || p.selected_hours.is_some()
            || p.selected_sessions.is_some();
        if p.projection.as_deref().is_some_and(|v| v != "overview")
            || (p.agent_scope.is_some() && p.key.is_some())
            || p.recent_keys.as_ref().is_some_and(|v| v.len() > 8)
            || p.agent_scope.as_deref().is_some_and(|v| v != "all")
            || (p.agent_scope.is_some() && p.agent_id.is_some())
            || p.agent_id.as_deref().is_some_and(|v| !is_valid_agent_id(v))
            || p.mode.as_deref().is_some_and(|v| v != "utc")
            || p.group_by.as_deref().is_some_and(|v| v != "instance")
            || p.include_historical == Some(true)
            || p.limit.is_some_and(|n| !(1..=1000).contains(&n))
            || p.query.as_ref().is_some_and(|s| s.len() > 256)
            || p.sort_direction
                .as_deref()
                .is_some_and(|s| !matches!(s, "asc" | "desc"))
            || p.sort
                .as_deref()
                .is_some_and(|s| !matches!(s, "recent" | "tokens" | "cost" | "messages" | "errors"))
            || p.selected_hours
                .as_ref()
                .is_some_and(|h| h.len() > 24 || h.iter().any(|&v| v > 23))
            || p.selected_days.as_ref().is_some_and(|d| d.len() > 3660)
            || p.selected_sessions.as_ref().is_some_and(|s| s.len() > 1000)
            || [p.start_date.as_deref(), p.end_date.as_deref()]
                .into_iter()
                .flatten()
                .any(|d| parse_date_to_days(d).is_none())
        {
            return Err(bad);
        }
        let days = match p.range.as_deref() {
            None => None,
            Some("7d") => Some(7),
            Some("30d") => Some(30),
            Some("90d") => Some(90),
            Some("1y") => Some(365),
            Some("all") => Some((now_ms() / 86_400_000) as u32 + 1),
            _ => return Err(bad),
        };
        if days.is_some() && (p.start_date.is_some() || p.end_date.is_some()) {
            return Err(bad);
        }
        let mut selected_days = HashSet::new();
        for raw in p.selected_days.unwrap_or_default() {
            selected_days.insert(parse_date_to_days(&raw).ok_or(bad)?);
        }
        let mut selected_sessions = HashSet::new();
        let key = |k: String| {
            normalize_session_key_input(Some(k))
                .filter(|k| k.len() <= 512)
                .ok_or(bad)
        };
        let mut selected_order = Vec::new();
        for raw in p.selected_sessions.unwrap_or_default() {
            let canonical = key(raw)?;
            if selected_sessions.insert(canonical.clone()) {
                selected_order.push(canonical);
            }
        }
        let recent = p
            .recent_keys
            .map(|keys| keys.into_iter().map(key).collect::<Result<Vec<_>, _>>())
            .transpose()?;
        let key = p.key.map(key).transpose()?;
        let agent = if p.agent_scope.is_some() {
            None
        } else {
            p.agent_id
                .map(|id| id.to_ascii_lowercase())
                .or_else(|| {
                    key.as_deref()
                        .and_then(|k| resolve_agent_id_from_session_key_input(k).ok())
                })
                .or_else(|| Some(DEFAULT_AGENT_ID.into()))
        };
        Ok(Self {
            key,
            agent,
            window: resolve_usage_window(p.start_date, p.end_date, days),
            selected_days,
            selected_hours: p.selected_hours.unwrap_or_default().into_iter().collect(),
            selected_sessions,
            query: overview::Query::parse(p.query.as_deref().unwrap_or(""))?,
            recent,
            overview,
            selected_order,
            offset: p.offset.unwrap_or_default(),
            limit: if p.projection.is_some() {
                50
            } else {
                p.limit.unwrap_or(50)
            },
            ascending: p.sort_direction.as_deref() == Some("asc"),
            sort: p.sort.unwrap_or_else(|| "recent".into()),
            weight: p.include_context_weight.unwrap_or(false),
        })
    }
    fn contains_time(&self, ms: u64) -> bool {
        let d = (ms / 86_400_000) as i64;
        d >= self.window.start_day && d <= self.window.end_day
    }
    fn session(&self, row: &SessionEntry) -> bool {
        self.key.as_ref().is_none_or(|k| k == &row.key)
            && self.agent.as_deref().is_none_or(|id| {
                id.eq_ignore_ascii_case(row.agent_id.as_deref().unwrap_or(DEFAULT_AGENT_ID))
            })
    }
    fn compare(&self, a: &Row, b: &Row) -> Ordering {
        if let Some(keys) = &self.recent {
            return keys
                .iter()
                .position(|k| k == &a.view.key)
                .cmp(&keys.iter().position(|k| k == &b.view.key));
        }
        let cmp = match self.sort.as_str() {
            "tokens" => a.tokens().cmp(&b.tokens()),
            "messages" => a.events.messages().cmp(&b.events.messages()),
            "cost" => a.selected.total.total_cmp(&b.selected.total),
            "errors" => Ordering::Equal,
            _ => a.view.updated_at_ms.cmp(&b.view.updated_at_ms),
        };
        let order = cmp
            .reverse()
            .then_with(|| b.view.updated_at_ms.cmp(&a.view.updated_at_ms))
            .then_with(|| a.view.key.cmp(&b.view.key));
        if self.ascending {
            order.reverse()
        } else {
            order
        }
    }
}

#[derive(Default)]
struct Events {
    allow: u64,
    review: u64,
    blocked: u64,
    decisions: u64,
    user: u64,
    assistant: u64,
    tools: u64,
}

impl Events {
    fn messages(&self) -> u64 {
        self.user + self.assistant + self.tools
    }
    fn add(&mut self, v: &Self) {
        self.allow += v.allow;
        self.review += v.review;
        self.blocked += v.blocked;
        self.decisions += v.decisions;
        self.user += v.user;
        self.assistant += v.assistant;
        self.tools += v.tools;
    }
    fn projection(&self) -> Value {
        json!({"total":self.messages(),"user":self.user,"assistant":self.assistant,"toolResults":self.tools,"toolCalls":0,"errors":0})
    }
}

/// Only fill missing display metadata from one compatible measured row.
/// Never reassign provider tokens or use this field in the selection itself.
fn attribute(row: &mut Value) {
    if !row["modelProvider"].is_null() && !row["model"].is_null() {
        return;
    }
    let Some(entries) = row["usage"]["modelUsage"].as_array() else {
        return;
    };
    let mut best = None;
    for entry in entries {
        if (!row["modelProvider"].is_null() && entry["provider"] != row["modelProvider"])
            || (!row["model"].is_null() && entry["model"] != row["model"])
        {
            continue;
        }
        let n = entry["totals"]["totalTokens"].as_u64().unwrap_or(0);
        if best.is_none_or(|(current, _)| n > current) {
            best = Some((n, entry));
        }
    }
    if let Some((_, item)) = best {
        let provider = item["provider"].clone();
        let model = item["model"].clone();
        if row["modelProvider"].is_null() && !provider.is_null() {
            row["modelProvider"] = provider;
        }
        if row["model"].is_null() && !model.is_null() {
            row["model"] = model;
        }
    }
}

struct Row {
    bill: Bill,
    selected: Totals,
    view: SessionUsageView,
    events: Events,
    session_id: String,
    provider: Option<String>,
    model: Option<String>,
}
impl Row {
    fn tokens(&self) -> u64 {
        self.selected.tokens.iter().sum()
    }
    fn project(&self) -> Value {
        let mut row = json!(self.view);
        row["sessionId"] = json!(self.session_id);
        row["scope"] = json!("instance");
        row["updatedAt"] = json!(self.view.updated_at_ms);
        row["usage"] = self.selected.projection();
        self.bill.calendar.annotate(&mut row["usage"]);
        row["usage"]["messageCounts"] = self.events.projection();
        row["hasContextWeight"] = json!(false);
        if let Some(v) = &self.provider {
            row["modelProvider"] = json!(v);
        }
        if let Some(v) = &self.model {
            row["model"] = json!(v);
        }
        if !self.bill.order.is_empty() {
            row["usage"]["modelUsage"] = Value::Array(self.bill.order.iter().map(|model| {
                let totals = &self.bill.models[model];
                json!({"provider":"openai","model":model,"count":totals.requests,"totals":totals.projection()})
            }).collect());
        }
        attribute(&mut row);
        row
    }
    fn build(entry: &SessionEntry, mut bill: Bill, filter: &Filter) -> Option<Self> {
        let mut events = Events::default();
        let mut last_action = None;
        let mut last_risk_score = 0;
        let mut updated_at_ms = 0;
        for event in &entry.history {
            if !filter.contains_time(event.at_ms) {
                continue;
            }
            updated_at_ms = updated_at_ms.max(event.at_ms);
            if event.kind == SessionHistoryKind::Decision {
                events.decisions += 1;
                match event.action {
                    Some(DecisionAction::Allow) => events.allow += 1,
                    Some(DecisionAction::Review) => events.review += 1,
                    Some(DecisionAction::Block) => events.blocked += 1,
                    None => {}
                }
                last_action = event.action;
                last_risk_score = event.risk_score.unwrap_or(0);
            } else {
                bill.calendar.message(event.at_ms);
                let source = event.source.as_deref().unwrap_or_default();
                if source.starts_with("agent.tool.") {
                    events.tools += 1;
                } else if source.starts_with("agent.assistant") || source == "chat.inject" {
                    events.assistant += 1;
                } else {
                    events.user += 1;
                }
            }
        }
        if events.messages() == 0
            && events.decisions == 0
            && bill.totals.requests == 0
            && filter.key.is_none()
        {
            return None;
        }
        if let Some(ms) = bill.calendar.last {
            updated_at_ms = updated_at_ms.max(ms);
        }
        if updated_at_ms == 0 {
            updated_at_ms = entry.updated_at_ms
        }
        let view = SessionUsageView {
            key: entry.key.clone(),
            kind: entry.kind,
            agent_id: entry.agent_id.clone(),
            channel: entry.channel.clone(),
            label: entry.label.clone(),
            spawned_by: entry.spawned_by.clone(),
            total_requests: events.decisions,
            allowed_count: events.allow,
            review_count: events.review,
            blocked_count: events.blocked,
            last_action,
            last_risk_score,
            updated_at_ms,
            context_weight: filter.weight.then_some(Value::Null),
        };
        let selected = if filter.selected_days.is_empty() {
            bill.totals.clone()
        } else {
            let mut scoped = Totals::default();
            for (day, totals) in &bill.daily {
                if filter.selected_days.contains(day) {
                    scoped.add(totals);
                }
            }
            scoped
        };
        Some(Self {
            selected,
            bill,
            view,
            events,
            session_id: entry.session_id.clone(),
            provider: entry.provider_override.clone().filter(|s| !s.is_empty()),
            model: entry.model_override.clone().filter(|s| !s.is_empty()),
        })
    }
}

impl Meter {
    async fn sessions_report(&self, registry: &SessionRegistry, f: Filter) -> Value {
        let ledger = self.ledger.lock().await;
        let mut bills = HashMap::<[u8; 32], Bill>::new();
        for entry in &ledger.entries {
            if f.contains_time(entry.at_ms) && f.agent.as_ref().is_none_or(|id| id == &entry.agent)
            {
                bills.entry(entry.tag).or_default().record(entry);
            }
        }
        let capped = ledger.capped;
        drop(ledger);
        let entries = registry.entries.lock().await;
        let mut rows = Vec::new();
        for entry in entries.values().filter(|v| f.session(v)) {
            let bill = bills
                .remove(&tag(&entry.key, &entry.session_id))
                .unwrap_or_default();
            if let Some(row) = Row::build(entry, bill, &f) {
                rows.push(row)
            }
        }
        drop(entries);
        Report::build(&rows, &f, capped)
    }
}

// Report only the actual provider observations for this session instance.
// Keep the legacy sessionKey moderation timeline separate from key-based
// token/cost points. No textual or moderation history is a billing record.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Series {
    key: Option<String>,
    agent_id: Option<String>,
    selected_days: Option<Vec<String>>,
    start_date: Option<String>,
    end_date: Option<String>,
    range: Option<String>,
    mode: Option<String>,
    max_points: Option<usize>,
}

fn fold(mut samples: Vec<(u64, Totals)>, max_points: usize) -> Vec<Value> {
    samples.sort_by_key(|(at, _)| *at);
    let step = samples.len().div_ceil(max_points).max(1);
    let mut cumulative_tokens = 0_u64;
    let mut cumulative_cost = 0_f64;
    samples
        .chunks(step)
        .map(|chunk| {
            let mut sum = Totals::default();
            for (_, value) in chunk {
                sum.add(value);
            }
            let [input, output, cache_read, cache_write] = sum.tokens;
            let n = input + output + cache_read + cache_write;
            cumulative_tokens += n;
            cumulative_cost += sum.total;
            json!({"timestamp":chunk[chunk.len()-1].0, "input":input,"output":output,
            "cacheRead":cache_read,"cacheWrite":cache_write,"totalTokens":n,
            "cost":sum.total,"cumulativeTokens":cumulative_tokens,"cumulativeCost":cumulative_cost})
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LogParams {
    key: String,
    agent_id: Option<String>,
    limit: Option<usize>,
}

// A local delivered turn has no per-message billing attribution. Never
// substitute decision logs, commands, injected or external tool output.
fn preview(event: &SessionHistoryEvent) -> Option<Value> {
    if event.kind != SessionHistoryKind::Send || event.command.is_some() {
        return None;
    }
    let role = match event.source.as_deref()? {
        "chat.local" => "user",
        "agent.assistant.local" => "assistant",
        _ => return None,
    };
    let text = event.text.as_deref()?.trim();
    if text.is_empty()
        || text.contains("⟦openclaw:ctx⟧")
        || text.contains("<active_memory_plugin>")
        || text.lines().any(|line| {
            let line = line.trim();
            line == "Context:"
                || line.starts_with("Delivery:")
                || line.contains("(untrusted metadata)")
        })
    {
        return None;
    }
    let mut units = 0;
    let mut content = String::new();
    for ch in text.chars() {
        units += ch.len_utf16();
        if units > 2000 {
            content.push('…');
            break;
        }
        content.push(ch);
    }
    Some(json!({"timestamp":event.at_ms,"role":role,"content":content}))
}

impl RpcDispatcher {
    pub(crate) async fn usage_logs_v4(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let Ok(p) = decode_params::<LogParams>(&req.params) else {
            return RpcDispatchOutcome::bad_request("invalid usage log params");
        };
        let Ok(key) = local_chat::check_agent(&p.key, p.agent_id.as_deref()) else {
            return RpcDispatchOutcome::not_found("session not found");
        };
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session runtime unavailable");
        }
        let sessions = self.sessions.entries.lock().await;
        let Some(entry) = sessions
            .get(&key)
            .filter(|r| r.agent_id.as_deref().unwrap_or(DEFAULT_AGENT_ID) == DEFAULT_AGENT_ID)
        else {
            return RpcDispatchOutcome::not_found("session not found");
        };
        let mut logs = entry.history.iter().filter_map(preview).collect::<Vec<_>>();
        logs.sort_by_key(|event| event["timestamp"].as_u64());
        let take = p.limit.unwrap_or(200).min(1000);
        let logs = logs.split_off(logs.len().saturating_sub(take));
        RpcDispatchOutcome::Handled(json!({"logs":logs}))
    }

    pub(in crate::gateway) async fn session_cost_series(
        &self,
        req: &RpcRequestFrame,
    ) -> RpcDispatchOutcome {
        let Ok(p) = decode_params::<Series>(&req.params) else {
            return RpcDispatchOutcome::bad_request("invalid time series params");
        };
        let Some(key) = normalize_session_key_input(p.key).filter(|k| k.len() <= 512) else {
            return RpcDispatchOutcome::bad_request("key is required");
        };
        let max_points = p.max_points.unwrap_or(200);
        if !(1..=1000).contains(&max_points)
            || p.agent_id
                .as_deref()
                .is_some_and(|id| !is_valid_agent_id(id))
        {
            return RpcDispatchOutcome::bad_request("invalid time series bounds or agent");
        }
        // Upstream returns all retained samples unless day selection is requested.
        let filter = if p.selected_days.is_some() {
            match Filter::parse(Params {
                selected_days: p.selected_days,
                start_date: p.start_date,
                end_date: p.end_date,
                range: p.range,
                mode: p.mode,
                ..Default::default()
            }) {
                Ok(f) => Some(f),
                Err(e) => return RpcDispatchOutcome::bad_request(e),
            }
        } else {
            if p.range.is_some()
                || p.mode.is_some()
                || p.start_date.is_some()
                || p.end_date.is_some()
            {
                return RpcDispatchOutcome::bad_request("date selection requires selectedDays");
            }
            None
        };
        let ledger = self.openai_meter.ledger.lock().await;
        let sessions = self.sessions.entries.lock().await;
        let Some(entry) = sessions.get(&key) else {
            return RpcDispatchOutcome::not_found("session not found");
        };
        let agent = entry.agent_id.as_deref().unwrap_or(DEFAULT_AGENT_ID);
        if p.agent_id
            .as_deref()
            .is_some_and(|id| !agent.eq_ignore_ascii_case(id))
        {
            return RpcDispatchOutcome::not_found("session not found");
        }
        let id = entry.session_id.clone();
        let instance = tag(&entry.key, &id);
        let mut unmeasured = 0;
        let mut samples = Vec::new();
        for observation in &ledger.entries {
            if observation.tag != instance
                || !agent.eq_ignore_ascii_case(&observation.agent)
                || filter.as_ref().is_some_and(|f| {
                    !f.contains_time(observation.at_ms)
                        || (!f.selected_days.is_empty()
                            && !f
                                .selected_days
                                .contains(&((observation.at_ms / 86_400_000) as i64)))
                })
            {
                continue;
            }
            if observation.value.measured == 0 {
                unmeasured += 1;
            } else {
                samples.push((observation.at_ms, observation.value.clone()));
            }
        }
        let capped = ledger.capped;
        drop(sessions);
        drop(ledger);
        let points = fold(samples, max_points);
        RpcDispatchOutcome::Handled(json!({
            "sessionId":id, "points":points,"count":points.len(),
            "source":"direct-openai-text-responses","estimate":true,"currency":"USD",
            "coverage":{"lifetime":"current-process","retainedInstancesOnly":true,
                "evicted":capped,"unmeasuredResponses":unmeasured}
        }))
    }

    pub(in crate::gateway) async fn session_cost_summary(
        &self,
        req: &RpcRequestFrame,
    ) -> RpcDispatchOutcome {
        let params = match decode_params::<Params>(&req.params) {
            Ok(p) => p,
            Err(_) => return RpcDispatchOutcome::bad_request("invalid sessions.usage params"),
        };
        let filter = match Filter::parse(params) {
            Ok(f) => f,
            Err(err) => return RpcDispatchOutcome::bad_request(err),
        };
        RpcDispatchOutcome::Handled(
            self.openai_meter
                .sessions_report(&self.sessions, filter)
                .await,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::chat_reads::tests::{read, request, send};
    async fn record(rpc: &RpcDispatcher, k: &str, model: &str, n: u64) {
        let scope = Scope::capture(&rpc.sessions, k).await.unwrap();
        rpc.openai_meter.record(&scope,model,"priority",&json!({
            "usage":{"input_tokens":n,"output_tokens":20,"input_tokens_details":{"cached_tokens":10}}
        })).await;
    }

    #[tokio::test]
    async fn budget_follows_session_instances_but_not_resets_or_page_boundaries() {
        let rpc = RpcDispatcher::new();
        let a = "agent:main:session:first";
        let b = "agent:main:session:next";
        let c = "agent:other:session:excluded";
        for (key, name) in [(a, "first"), (b, "next"), (c, "excluded")] {
            send(&rpc, key, name, "contents-not-for-usage", "chat.local").await;
        }
        send(
            &rpc,
            a,
            "assistant",
            "contents-not-for-usage",
            "agent.assistant.local",
        )
        .await;
        send(&rpc, a, "tool", "private-tool-output", "agent.tool.read").await;
        record(&rpc, a, "gpt-6.3-astra", 100).await;
        record(&rpc, a, "gpt-6.2-sol", 50).await;
        record(&rpc, b, "gpt-6.3-astra", 1000).await;
        record(&rpc, c, "gpt-6.2-sol", 2000).await;
        let all = read(&rpc, "sessions.usage", json!({"limit":1,"sort":"tokens"})).await;
        assert_eq!(all["sessions"][0]["key"], b);
        assert_eq!(all["sessions"][0]["usage"]["totalTokens"], 1020);
        assert_eq!(all["totals"]["totalTokens"], 1210);
        assert_eq!(all["total"], 2);
        assert_eq!(all["count"], 1);
        assert_eq!(all["hasMore"], true);
        assert_eq!(all["aggregates"]["messages"]["total"], 4);
        assert_eq!(all["aggregates"]["messages"]["toolResults"], 1);
        assert_eq!(all["aggregates"]["byModel"].as_array().unwrap().len(), 2);
        assert_eq!(
            all["aggregates"]["byProvider"][0]["totals"]["totalTokens"],
            1210
        );
        assert_eq!(all["aggregates"]["daily"][0]["totalTokens"], 1210);
        for secret in ["excluded", "contents-not-for-usage", "private-tool-output"] {
            assert!(!all.to_string().contains(secret));
        }
        let page = read(
            &rpc,
            "sessions.usage",
            json!({"limit":1,"offset":1,"sort":"tokens"}),
        )
        .await;
        assert_eq!(page["totals"], all["totals"]);
        assert_eq!(page["sessions"][0]["key"], a);
        let row = &page["sessions"][0];
        assert_eq!(row["modelProvider"], "openai");
        assert_eq!(row["model"], "gpt-6.3-astra");
        assert_eq!(row["usage"]["modelUsage"][0]["count"], 1);
        assert_eq!(row["usage"]["modelUsage"][1]["totals"]["totalTokens"], 70);
        // Fill the missing half from a consistent (not necessarily largest)
        // measured row. This annotation cannot change the sums.
        {
            let mut entries = rpc.sessions.entries.lock().await;
            entries.get_mut(a).unwrap().model_override = Some("gpt-6.2-sol".into());
        }
        let selected = read(&rpc, "sessions.usage", json!({"key":a})).await;
        assert_eq!(selected["sessions"][0]["model"], "gpt-6.2-sol");
        assert_eq!(selected["sessions"][0]["modelProvider"], "openai");
        assert_eq!(selected["sessions"][0]["usage"], row["usage"]);
        assert_eq!(
            selected["aggregates"]["byProvider"][0]["totals"]["totalTokens"],
            190
        );
        let filtered = read(&rpc, "sessions.usage", json!({"key":a})).await;
        assert_eq!(filtered["totals"]["totalTokens"], 190);
        let other = read(&rpc, "sessions.usage", json!({"agentId":"other"})).await;
        assert_eq!(other["totals"]["totalTokens"], 2020);
        let combined = read(&rpc, "sessions.usage", json!({"agentScope":"all"})).await;
        assert_eq!(combined["totals"]["totalTokens"], 3230);
        let subset = read(
            &rpc,
            "sessions.usage",
            json!({"agentScope":"all","selectedSessions":[a,c],"query":"EXCLUDED"}),
        )
        .await;
        assert_eq!(subset["totals"]["totalTokens"], 2020);
        let prior = read(
            &rpc,
            "sessions.usage",
            json!({"key":a,"selectedDays":["2001-01-01"]}),
        )
        .await;
        assert_eq!(prior["totals"]["totalTokens"], 0);
        let old = Scope::capture(&rpc.sessions, a).await.unwrap();
        read(&rpc, "sessions.reset", json!({"key":a})).await;
        assert_ne!(old.tag, Scope::capture(&rpc.sessions, a).await.unwrap().tag);
        rpc.openai_meter
            .record(
                &old,
                "gpt-6.3-astra",
                "default",
                &json!({"usage":{"input_tokens":2000,"output_tokens":1}}),
            )
            .await;
        let new = read(&rpc, "sessions.usage", json!({"key":a})).await;
        assert_eq!(new["totals"]["totalTokens"], 0);
        let lifetime = read(&rpc, "usage.cost", json!({})).await;
        assert_eq!(lifetime["totals"]["totalTokens"], 3211);
    }

    #[test]
    fn attribution_respects_saved_metadata_and_preserves_first_ties() {
        let measured = |provider: &str, model: &str, n: u64| json!({"provider":provider, "model":model, "count":1,"totals":{"totalTokens":n}});
        let first = measured("small", "short", 10);
        let larger = measured("large", "long", 30);
        let mut fixtures = Vec::new();
        for (mut row, usage, expected) in [
            (json!({}), json!([first, larger]), json!(["large", "long"])),
            (
                json!({"modelProvider":"saved","model":"choice"}),
                json!([first, larger]),
                json!(["saved", "choice"]),
            ),
            (
                json!({"modelProvider":"small"}),
                json!([first, larger, measured("small", "other", 5)]),
                json!(["small", "short"]),
            ),
            (
                json!({"model":"short"}),
                json!([first, larger, measured("other", "short", 5)]),
                json!(["small", "short"]),
            ),
            (
                json!({"modelProvider":"private"}),
                json!([first, larger]),
                json!(["private", null]),
            ),
            (
                json!({"model":"absent"}),
                json!([first, larger]),
                json!([null, "absent"]),
            ),
            (
                json!({}),
                json!([first, measured("anon", "other", 10)]),
                json!(["small", "short"]),
            ),
            (
                json!({}),
                json!([measured("z", "b", 0), measured("a", "a", 0)]),
                json!(["z", "b"]),
            ),
            (json!({}), json!(null), json!([null, null])),
            (json!({}), json!([]), json!([null, null])),
        ] {
            row["usage"] = json!({"modelUsage":usage});
            let before = row.clone();
            attribute(&mut row);
            assert_eq!(json!([row["modelProvider"], row["model"]]), expected);
            assert_eq!(row["usage"], before["usage"]);
            fixtures.push(json!([before, row]));
        }
        println!("attribution-fixture:{}", json!(fixtures));
    }

    #[tokio::test]
    async fn local_log_tail_excludes_metadata_and_commands() {
        let rpc = RpcDispatcher::new();
        let k = "agent:main:session:logs";
        let prefix = "a".repeat(1999);
        send(&rpc, k, "one", &format!("{prefix}📖tail"), "chat.local").await;
        send(&rpc, k, "two", " answer ", "agent.assistant.local").await;
        send(&rpc, k, "three", "private tool", "agent.tool.read").await;
        send(&rpc, k, "four", "info ⟦openclaw:ctx⟧ private", "chat.local").await;
        send(&rpc, k, "five", "private injection", "chat.inject").await;
        let make = |params| RpcRequestFrame {
            id: "x".into(),
            method: "sessions.usage.logs".into(),
            params,
        };
        let RpcDispatchOutcome::Handled(response) =
            rpc.usage_logs_v4(&make(json!({"key":k}))).await
        else {
            panic!()
        };
        assert_eq!(response["logs"].as_array().unwrap().len(), 2);
        assert_eq!(response["logs"][0]["content"], format!("{prefix}…"));
        assert_eq!(response["logs"][1]["content"], "answer");
        assert!(!response.to_string().contains("private"));
        let RpcDispatchOutcome::Handled(response) =
            rpc.usage_logs_v4(&make(json!({"key":k,"limit":0}))).await
        else {
            panic!()
        };
        assert_eq!(response, json!({"logs":[]}));
        assert!(matches!(
            rpc.usage_logs_v4(&make(json!({"key":k,"agentId":"other"})))
                .await,
            RpcDispatchOutcome::Error { code: 404, .. }
        ));
    }

    #[tokio::test]
    async fn report_matches_scoped_and_table_populations() {
        let rpc = RpcDispatcher::new();
        let a = "agent:main:session:alpha";
        let b = "agent:main:session:beta";
        let c = "agent:other:session:gamma";
        let model = "gpt-6.3-astra";
        let mut timeline = json!({});
        for (k, day, hour, n) in [
            (a, "2026-12-12", 10_u64, 200),
            (b, "2026-12-12", 13, 100),
            (c, "2026-12-13", 10, 500),
        ] {
            let t = parse_date_to_days(day).unwrap() as u64 * 86_400_000 + hour * 3_600_000;
            send(&rpc, k, "id", "private-body", "chat.local").await;
            let scope = Scope::capture(&rpc.sessions, k).await.unwrap();
            let mut entries = rpc.sessions.entries.lock().await;
            let entry = entries.get_mut(k).unwrap();
            entry.history.back_mut().unwrap().at_ms = t;
            entry.updated_at_ms = t;
            if k == b {
                entry.label = Some("Blue \"Sky\"".into());
            }
            drop(entries);
            rpc.openai_meter.push(Entry{at_ms:t,tag:scope.tag,agent:scope.agent.clone(),model:model.into(),
                value:observe(model,"default",&json!({"usage":{"input_tokens":n,"output_tokens":10,"input_tokens_details":{"cached_tokens":0}}}))}).await;
            timeline[k] = json!([day, hour * 4, n + 10]);
        }
        let mut cases = vec![];
        for options in [
            json!({}),
            json!({"selectedSessions":[a,c],"sort":"tokens"}),
            json!({"selectedDays":["2026-12-13"]}),
            json!({"selectedHours":[10]}),
            json!({"query":"mintokens:0.13k provider:openai"}),
            json!({"recentKeys":[c,a]}),
            json!({"offset":1,"sort":"cost","sortDirection":"asc","limit":1}),
            json!({"selectedSessions":[b,"agent:main:session:absent"]}),
            json!({"selectedDays":["2026-12-12"],"selectedSessions":[a,c],"selectedHours":[10]}),
            json!({"query":"key:*:?lpha"}),
            json!({"query":"key:agent:main:session:* model:missing model:astra"}),
            json!({"query":"label:\"Blue \"\"Sky\"\"\""}),
            json!({"query":"mincost:$0.002 maxmessages:1 has:model has:provider"}),
            json!({"query":"agent:other channel:dm channel:session"}),
            json!({"query":"has:tools"}),
            json!({"selectedSessions":[a,b],"selectedDays":["2026-12-13"]}),
            json!({"recentKeys":[b,c],"sortDirection":"asc"}),
            json!({"query":"\"blue\"","sort":"messages"}),
        ] {
            let mut params = options.clone();
            params["agentScope"] = json!("all");
            params["range"] = json!("all");
            // The gateway fixes overview projection at 50 regardless of
            // requested limit. A non-projected sort uses the caller's limit.
            if options.get("limit").is_none() {
                params["projection"] = json!("overview");
            }
            let report = read(&rpc, "sessions.usage", params).await;
            assert!(!report.to_string().contains("private-body"));
            cases.push(json!([options, report]));
        }
        assert_eq!(cases[0][1]["totals"]["totalTokens"], 830);
        assert_eq!(cases[1][1]["overview"]["tableSessionCount"], 3);
        assert_eq!(cases[1][1]["totals"]["totalTokens"], 720);
        assert_eq!(cases[3][1]["totals"]["totalTokens"], 720);
        assert_eq!(cases[4][1]["totals"]["totalTokens"], 720);
        assert_eq!(cases[6][1]["sessions"][0]["key"], a);
        assert_eq!(cases[6][1]["count"], 1);
        let fixed = read(
            &rpc,
            "sessions.usage",
            json!({"projection":"overview","limit":1,"range":"all","agentScope":"all"}),
        )
        .await;
        assert_eq!(fixed["overview"]["limit"], 50);
        assert_eq!(fixed["count"], 3);
        assert_eq!(cases[7][1]["overview"]["selectedUsageComplete"], false);
        assert_eq!(cases[8][1]["totals"]["totalTokens"], 210);
        assert_eq!(cases[9][1]["totals"]["totalTokens"], 210);
        assert_eq!(cases[10][1]["totals"]["totalTokens"], 320);
        assert_eq!(cases[11][1]["totals"]["totalTokens"], 110);
        assert_eq!(cases[14][1]["totals"]["totalTokens"], 0);
        assert_eq!(
            cases[15][1]["aggregates"]["costDaily"][0]["totalTokens"],
            320
        );
        assert_eq!(cases[15][1]["totals"]["totalTokens"], 0);
        println!("report-fixture:{}", json!([timeline, cases]));
    }

    #[tokio::test]
    async fn series_fold_uses_measured_current_instance_and_same_filters_only() {
        let rpc = RpcDispatcher::new();
        let key = "agent:main:session:meter";
        let other = "agent:other:session:meter";
        let excluded = "agent:main:session:exclude";
        let ms = parse_date_to_days("2026-12-12").unwrap() as u64 * 86_400_000;
        let model = "gpt-6.3-astra";
        for name in [key, other, excluded] {
            send(&rpc, name, "entry", "private-body", "chat.local").await;
            let scope = Scope::capture(&rpc.sessions, name).await.unwrap();
            let mut entries = rpc.sessions.entries.lock().await;
            let entry = entries.get_mut(name).unwrap();
            entry.history.back_mut().unwrap().at_ms = ms + 1;
            drop(entries);
            for (at, n) in [
                (3, 30),
                (2, 20),
                (2, 25),
                (1, 10),
                (4, 40),
                (3_600_000, 50),
                (86_400_000, 60),
            ] {
                rpc.openai_meter
                    .push(Entry {
                        at_ms: ms + at,
                        tag: scope.tag,
                        agent: scope.agent.clone(),
                        model: model.into(),
                        value: observe(
                            model,
                            "default",
                            &json!({"usage":{"input_tokens":n,"output_tokens":1,
                       "input_tokens_details":{"cached_tokens":2,"cache_write_tokens":1}}}),
                        ),
                    })
                    .await;
            }
        }
        let scope = Scope::capture(&rpc.sessions, key).await.unwrap();
        rpc.openai_meter
            .push(Entry {
                at_ms: ms + 3,
                tag: scope.tag,
                agent: "main".into(),
                model: model.into(),
                value: observe(model, "default", &json!({"error":"no provider counts"})),
            })
            .await;
        let params = json!({"key":key,"startDate":"2026-12-12","endDate":"2026-12-13","selectedDays":["2026-12-12"]});
        let summary = read(&rpc, "sessions.usage", params.clone()).await;
        let detailed = read(&rpc, "sessions.usage.timeseries", params.clone()).await;
        let points = detailed["points"].as_array().unwrap();
        assert_eq!(detailed["sessionId"], summary["sessions"][0]["sessionId"]);
        assert_eq!(detailed["coverage"]["unmeasuredResponses"], 1);
        assert_eq!(points.len(), 6);
        assert_eq!(points[0]["input"], 7);
        assert_eq!(points[1]["input"], 17);
        assert_eq!(points[2]["input"], 22);
        assert_eq!(points.last().unwrap()["cumulativeTokens"], 181);
        assert_eq!(summary["totals"]["totalTokens"], 181);
        assert_eq!(summary["aggregates"]["daily"][0]["totalTokens"], 181);
        let selected = read(
            &rpc,
            "sessions.usage",
            json!({"agentId":"main","selectedSessions":[key,other,excluded],
            "selectedHours":[0],"query":"meter","selectedDays":["2026-12-12"],"range":"all"}),
        )
        .await;
        // Hour zero admits this session; it does not remove its hour-one
        // spend. The day selection limits just the compact row and table.
        assert_eq!(selected["totals"]["totalTokens"], 181);
        assert_eq!(selected["sessions"][0]["usage"]["totalTokens"], 181);
        assert_eq!(selected["aggregates"]["messages"]["total"], 1);
        assert_eq!(
            selected["aggregates"]["byModel"][0]["totals"]["totalTokens"],
            242
        );
        assert_eq!(selected["overview"]["hourTokens"][0], 191);
        assert_eq!(selected["overview"]["hourTokens"][1], 51);
        assert_eq!(selected["total"], 1);
        for response in [&selected, &detailed] {
            for forbidden in [other, excluded, "private-body", "no provider counts"] {
                assert!(!response.to_string().contains(forbidden));
            }
        }
        let mut fixtures = Vec::new();
        for max in [1, 2, 3, 4, 5, 6, 200] {
            let mut p = params.clone();
            p["maxPoints"] = json!(max);
            let folded = read(&rpc, "sessions.usage.timeseries", p).await;
            let buckets = folded["points"].as_array().unwrap();
            assert!(buckets.len() <= max);
            let last = buckets.last().unwrap();
            assert_eq!(last["cumulativeTokens"], 181);
            let full_cost = summary["totals"]["totalCost"].as_f64().unwrap();
            assert!((last["cumulativeCost"].as_f64().unwrap() - full_cost).abs() < 1e-12);
            if max == 4 {
                assert_eq!(buckets.len(), 3);
                assert_eq!(buckets[0]["timestamp"], ms + 2);
                assert_eq!(buckets[0]["cacheRead"], 4);
                assert_eq!(buckets[0]["cacheWrite"], 2);
            }
            fixtures.push(json!([max, buckets]));
        }
        println!("fold-fixture:{}", json!([points, fixtures]));
        for bad in [
            json!({"key":key,"sessionKey":other}),
            json!({"key":key,"agentId":"other"}),
            json!({"key":key,"maxPoints":0}),
            json!({"key":key,"maxPoints":1001}),
            json!({"key":key,"selectedDays":["2026-02-29"]}),
            json!({"key":key,"selectedDays":[],"mode":"specific"}),
            json!({"key":key,"selectedHours":[0]}),
            json!({"sessionKey":key,"selectedDays":[]}),
        ] {
            assert!(matches!(
                request(&rpc, "sessions.usage.timeseries", bad).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        read(&rpc, "sessions.reset", json!({"key":key})).await;
        let after = read(&rpc, "sessions.usage.timeseries", params).await;
        assert_ne!(after["sessionId"], detailed["sessionId"]);
        assert_eq!(after["points"], json!([]));
        let day = (ms / 86_400_000) as i64;
        for _ in 0..KEEP {
            rpc.openai_meter
                .insert(day, "main", Totals::default())
                .await;
        }
        for name in ["sessions.usage", "sessions.usage.timeseries"] {
            let evicted = read(&rpc, name, json!({"key":excluded})).await;
            assert_eq!(evicted["coverage"]["evicted"], true);
            assert_eq!(evicted["coverage"]["retainedInstancesOnly"], true);
        }
    }

    #[tokio::test]
    async fn invalid_usage_filters_are_not_ignored() {
        let rpc = RpcDispatcher::new();
        for p in [
            json!({"agentScope":"all","agentId":"main"}),
            json!({"groupBy":"family"}),
            json!({"mode":"specific"}),
            json!({"selectedDays":["2000-99-99"]}),
            json!({"selectedHours":[-1]}),
            json!({"selectedHours":[24]}),
            json!({"limit":0}),
            json!({"limit":1001}),
            json!({"selectedSessions":[""]}),
            json!({"startDate":"2001-01-01","range":"90d"}),
            json!({"key":"a","sessionKey":"b"}),
            json!({"includeHistorical":true}),
            json!({"sort":"unknown"}),
        ] {
            assert!(matches!(
                request(&rpc, "sessions.usage", p).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
    }
}
