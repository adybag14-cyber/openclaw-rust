//! Scope only retained, current local sessions. Authentication stays at
//! the gateway. Never synthesize token counts from moderation events.
use super::*;
use sha2::{Digest, Sha256};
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
    models: BTreeMap<String, Totals>,
}

impl Bill {
    fn record(&mut self, e: &Entry) {
        self.totals.add(&e.value);
        self.daily.entry(e.day).or_default().add(&e.value);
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
    selected_sessions: Option<Vec<String>>,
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
    selected_sessions: HashSet<String>,
    query: String,
    offset: usize,
    limit: usize,
    ascending: bool,
    sort: String,
    weight: bool,
}

impl Filter {
    fn parse(p: Params) -> Result<Self, &'static str> {
        let bad = "invalid or unsupported sessions.usage selection";
        if p.agent_scope.as_deref().is_some_and(|v| v != "all")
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
                .is_some_and(|s| !matches!(s, "recent" | "tokens" | "cost" | "messages"))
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
        for raw in p.selected_sessions.unwrap_or_default() {
            selected_sessions.insert(key(raw)?);
        }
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
            selected_sessions,
            query: p.query.unwrap_or_default().trim().to_lowercase(),
            offset: p.offset.unwrap_or_default(),
            limit: p.limit.unwrap_or(50),
            ascending: p.sort_direction.as_deref() == Some("asc"),
            sort: p.sort.unwrap_or_else(|| "recent".into()),
            weight: p.include_context_weight.unwrap_or(false),
        })
    }
    fn day(&self, d: i64) -> bool {
        d >= self.window.start_day
            && d <= self.window.end_day
            && (self.selected_days.is_empty() || self.selected_days.contains(&d))
    }
    fn session(&self, row: &SessionEntry) -> bool {
        self.key.as_ref().is_none_or(|k| k == &row.key)
            && (self.selected_sessions.is_empty() || self.selected_sessions.contains(&row.key))
            && self.agent.as_deref().is_none_or(|id| {
                id.eq_ignore_ascii_case(row.agent_id.as_deref().unwrap_or(DEFAULT_AGENT_ID))
            })
            && (self.query.is_empty()
                || [
                    Some(row.key.as_str()),
                    row.label.as_deref(),
                    row.presentation_name.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(&self.query)))
    }
    fn compare(&self, a: &Row, b: &Row) -> Ordering {
        let cmp = match self.sort.as_str() {
            "tokens" => a.tokens().cmp(&b.tokens()),
            "messages" => a.events.messages().cmp(&b.events.messages()),
            "cost" => a.bill.totals.total.total_cmp(&b.bill.totals.total),
            _ => a.view.updated_at_ms.cmp(&b.view.updated_at_ms),
        };
        let order = if self.ascending { cmp } else { cmp.reverse() };
        order.then_with(|| a.view.key.cmp(&b.view.key))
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
        json!({"total":self.messages(),"user":self.user,"assistant":self.assistant,"toolResults":self.tools})
    }
}

struct Row {
    bill: Bill,
    view: SessionUsageView,
    events: Events,
}
impl Row {
    fn tokens(&self) -> u64 {
        self.bill.totals.tokens.iter().sum()
    }
    fn project(&self) -> Value {
        let mut row = json!(self.view);
        row["usage"] = self.bill.totals.projection();
        row["usage"]["messageCounts"] = self.events.projection();
        row["hasContextWeight"] = json!(false);
        row
    }
    fn build(entry: &SessionEntry, bill: Bill, filter: &Filter) -> Option<Self> {
        let mut events = Events::default();
        let mut last_action = None;
        let mut last_risk_score = 0;
        let mut updated_at_ms = 0;
        for event in &entry.history {
            if !filter.day((event.at_ms / 86_400_000) as i64) {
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
        Some(Self { bill, view, events })
    }
}

fn groups(items: BTreeMap<String, Totals>, dimension: &str) -> Vec<Value> {
    items
        .into_iter()
        .map(|(label, totals)| json!({(dimension):label,"totals":totals.projection()}))
        .collect()
}

impl Meter {
    async fn sessions_report(&self, registry: &SessionRegistry, f: Filter) -> Value {
        let ledger = self.ledger.lock().await;
        let mut bills = HashMap::<[u8; 32], Bill>::new();
        for entry in &ledger.entries {
            if f.day(entry.day) && f.agent.as_ref().is_none_or(|id| id == &entry.agent) {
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
        let mut agent = BTreeMap::<String, Totals>::new();
        let mut channel = BTreeMap::<String, Totals>::new();
        let mut sums = Bill::default();
        let mut events = Events::default();
        for row in &rows {
            sums.add(&row.bill);
            events.add(&row.events);
            agent
                .entry(
                    row.view
                        .agent_id
                        .clone()
                        .unwrap_or_else(|| DEFAULT_AGENT_ID.into()),
                )
                .or_default()
                .add(&row.bill.totals);
            if let Some(c) = row.view.channel.as_ref() {
                channel.entry(c.clone()).or_default().add(&row.bill.totals);
            }
        }
        rows.sort_by(|a, b| f.compare(a, b));
        let sessions = rows
            .iter()
            .skip(f.offset)
            .take(f.limit)
            .map(Row::project)
            .collect::<Vec<_>>();
        let now = now_ms();
        let daily = sums
            .daily
            .iter()
            .map(|(&day, value)| {
                let mut row = value.projection();
                let (y, m, d) = civil_from_days(day);
                row["date"] = json!(format!("{y:04}-{m:02}-{d:02}"));
                row
            })
            .collect::<Vec<_>>();
        let providers = if sums.totals.requests > 0 {
            vec![json!({"provider":"openai","totals":sums.totals.projection()})]
        } else {
            vec![]
        };
        json!({
            "updatedAt":now,"generatedAtMs":now,"sessionKey":f.key,
            "startDate":f.window.start_date,"endDate":f.window.end_date,
            "range":{"startDate":f.window.start_date,"endDate":f.window.end_date,"days":f.window.days},
            "source":"direct-openai-text-responses","estimate":true,"currency":"USD",
            "coverage":{"lifetime":"current-process","evicted":capped,"retainedInstancesOnly":true},
            "totals":sums.totals.projection(),
            "aggregates":{"messages":events.projection(),"daily":daily,"byProvider":providers,
                "byModel":groups(sums.models,"model"),"byAgent":groups(agent,"agentId"),"byChannel":groups(channel,"channel")},
            "actions":{"allow":events.allow,"review":events.review,"block":events.blocked},
            "count":sessions.len(),"sessions":sessions,"total":rows.len(),"offset":f.offset,
            "hasMore":f.offset.saturating_add(sessions.len())<rows.len()
        })
    }
}

impl RpcDispatcher {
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

    #[tokio::test]
    async fn invalid_usage_filters_are_not_ignored() {
        let rpc = RpcDispatcher::new();
        for p in [
            json!({"agentScope":"all","agentId":"main"}),
            json!({"groupBy":"family"}),
            json!({"mode":"specific"}),
            json!({"selectedDays":["2000-99-99"]}),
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
