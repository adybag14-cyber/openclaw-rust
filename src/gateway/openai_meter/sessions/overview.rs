//! In-process usage projection for current local session instances.
//! Distinguish matched rows, a table page, and the selected accounting set.
use super::*;
use std::collections::BTreeSet;

const DAY: u64 = 86_400_000;
const HOUR: u64 = 3_600_000;
const QUARTER: u64 = 900_000;

#[derive(Default)]
struct Bucket {
    tokens: u64,
    messages: u64,
}
#[derive(Default)]
pub(super) struct Calendar {
    first: Option<u64>,
    pub(super) last: Option<u64>,
    slots: BTreeMap<u64, Bucket>,
}
impl Calendar {
    fn touch(&mut self, ms: u64) -> &mut Bucket {
        self.first = Some(self.first.map_or(ms, |v| v.min(ms)));
        self.last = Some(self.last.map_or(ms, |v| v.max(ms)));
        self.slots.entry(ms / QUARTER).or_default()
    }
    pub(super) fn record(&mut self, ms: u64, value: &Totals) {
        self.touch(ms).tokens += value.tokens.iter().sum::<u64>();
    }
    pub(super) fn message(&mut self, ms: u64) {
        self.touch(ms).messages += 1;
    }
    fn duration(&self) -> u64 {
        self.first
            .zip(self.last)
            .map_or(0, |(a, b)| b.saturating_sub(a))
    }
    pub(super) fn annotate(&self, data: &mut Value) {
        if let (Some(a), Some(b)) = (self.first, self.last) {
            data["firstActivity"] = json!(a);
            data["lastActivity"] = json!(b);
            data["durationMs"] = json!(self.duration());
        }
    }
    fn day_selected(&self, selected: &HashSet<i64>, fallback: u64) -> bool {
        selected.is_empty()
            || if self.slots.is_empty() {
                selected.contains(&((fallback / DAY) as i64))
            } else {
                self.slots
                    .keys()
                    .any(|i| selected.contains(&((i / 96) as i64)))
            }
    }
    fn hour_selected(&self, selected: &HashSet<u8>, fallback: u64) -> bool {
        if selected.is_empty() {
            return true;
        }
        // A selected hour admits a *session*, not just observations within
        // the matching hour. Prefer measured quarters over duration estimates.
        if self.slots.values().any(|v| v.tokens > 0) {
            return self
                .slots
                .iter()
                .any(|(i, v)| v.tokens > 0 && selected.contains(&((i / 4 % 24) as u8)));
        }
        let lo = self.first.unwrap_or(fallback) / HOUR;
        let hi = self.last.unwrap_or(fallback) / HOUR;
        (lo..=hi.min(lo + 23)).any(|h| selected.contains(&((h % 24) as u8)))
    }
}

#[derive(Default)]
pub(super) struct Query(BTreeMap<String, Vec<String>>);
fn number(s: &str) -> Option<f64> {
    let s = s.strip_prefix('$').unwrap_or(s);
    let (raw, multiplier) = if let Some(v) = s.strip_suffix('k') {
        (v, 1000.)
    } else if let Some(v) = s.strip_suffix('m') {
        (v, 1_000_000.)
    } else {
        (s, 1.)
    };
    if raw.starts_with('.')
        || raw.ends_with('.')
        || !raw.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    let n = raw.parse::<f64>().ok()? * multiplier;
    (n.is_finite() && n <= 9_007_199_254_740_991.).then_some(n)
}
// A bounded, literal tokenizer. Quoted values may contain whitespace;
// two adjacent quote marks inside a value denote one literal quote.
fn terms(text: &str) -> Option<Vec<&str>> {
    let mut result = Vec::new();
    let mut quoted = false;
    let mut begin = 0;
    for (i, c) in text.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted && c.is_whitespace() {
            if begin < i {
                result.push(&text[begin..i]);
            }
            begin = i + c.len_utf8();
        }
    }
    if begin < text.len() {
        result.push(&text[begin..]);
    }
    (!quoted).then_some(result)
}

fn unquote(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(text)
}

// Glob keys use UTF-16 code units, like the upstream JavaScript client.
// No regular expression or recursive pattern evaluation is involved.
fn key_matches(text: &str, pattern: &str) -> bool {
    let text = text.to_lowercase();
    if !pattern.contains(['*', '?']) {
        return text.contains(pattern);
    }
    let text = text.encode_utf16().collect::<Vec<_>>();
    let tokens = pattern.encode_utf16().collect::<Vec<_>>();
    let mut pos = 0;
    let mut step = 0;
    let mut wildcard = None;
    let ordinary = |c| !matches!(c, 10 | 13 | 0x2028 | 0x2029);
    while pos < text.len() {
        match tokens.get(step).copied() {
            Some(42) => {
                step += 1;
                wildcard = Some((step, pos));
            }
            Some(t) if t == text[pos] || (t == 63 && ordinary(text[pos])) => {
                step += 1;
                pos += 1;
            }
            _ => match wildcard {
                Some((start, retry)) if retry < text.len() && ordinary(text[retry]) => {
                    step = start;
                    pos = retry + 1;
                    wildcard = Some((start, pos));
                }
                _ => return false,
            },
        }
    }
    tokens[step..].iter().all(|n| *n == 42)
}

impl Query {
    pub(super) fn parse(query: &str) -> Result<Self, &'static str> {
        let bad = "malformed or unsupported usage query";
        let mut fields = Self::default();
        for raw in terms(query).ok_or(bad)? {
            let term = unquote(raw);
            let (k, v) = term
                .split_once(':')
                .filter(|(k, _)| !k.is_empty())
                .unwrap_or(("", term));
            let k = k.trim().to_lowercase();
            let v = unquote(v).replace("\"\"", "\"").trim().to_lowercase();
            if v.is_empty() {
                return Err(bad);
            }
            match k.as_str() {
                "" | "key" | "session" | "id" | "label" | "agent" | "channel" | "model"
                | "provider" | "chat" | "tool" => {}
                "has"
                    if matches!(
                        v.as_str(),
                        "model" | "provider" | "usage" | "context" | "tools" | "errors"
                    ) => {}
                "mintokens" | "maxtokens" | "mincost" | "maxcost" | "minmessages"
                | "maxmessages"
                    if number(&v).is_some() => {}
                _ => return Err(bad),
            }
            fields.0.entry(k).or_default().push(v);
        }
        Ok(fields)
    }
    fn admits(&self, r: &Row) -> bool {
        let contains = |s: &str, v: &str| s.to_lowercase().contains(v);
        self.0.iter().all(|(k, terms)| {
            let check = |v: &String| {
                let key = || contains(&r.view.key, v) || contains(&r.session_id, v);
                let label = || r.view.label.as_deref().is_some_and(|s| contains(s, v));
                let model = |text: &str| {
                    r.model.as_deref().is_some_and(|s| contains(s, text))
                        || r.bill.models.keys().any(|s| contains(s, text))
                };
                let provider = |text: &str| {
                    r.provider.as_deref().is_some_and(|s| contains(s, text))
                        || (!r.bill.models.is_empty() && "openai".contains(text))
                };
                match k.as_str() {
                    "" => key() || label(),
                    "label" => label(),
                    "key" | "session" | "id" => {
                        key_matches(&r.view.key, v) || key_matches(&r.session_id, v)
                    }
                    // No chatType or measured per-tool calls in this local subset.
                    "chat" | "tool" => false,
                    "agent" => r.view.agent_id.as_deref().is_some_and(|s| contains(s, v)),
                    "channel" => r.view.channel.as_deref().is_some_and(|s| contains(s, v)),
                    "model" => model(v),
                    "provider" => provider(v),
                    "has" => match v.as_str() {
                        "model" => model(""),
                        "provider" => provider(""),
                        "usage" => true,
                        _ => false,
                    },
                    _ => {
                        let x = if k.ends_with("tokens") {
                            r.bill.totals.tokens.iter().sum::<u64>() as f64
                        } else if k.ends_with("messages") {
                            r.events.messages() as f64
                        } else {
                            r.bill.totals.total
                        };
                        number(v).is_some_and(|threshold| {
                            if k.starts_with("min") {
                                x >= threshold
                            } else {
                                x <= threshold
                            }
                        })
                    }
                }
            };
            if matches!(k.as_str(), "channel" | "model" | "provider" | "tool") {
                terms.iter().any(check)
            } else {
                terms.iter().all(check)
            }
        })
    }
}

fn day_label(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}
fn daily_totals(day: i64, totals: &Totals) -> Value {
    let mut v = totals.projection();
    v["date"] = json!(day_label(day));
    v["tokens"] = v["totalTokens"].clone();
    v["cost"] = v["totalCost"].clone();
    v
}
fn groups(items: BTreeMap<String, Totals>, dimension: &str) -> Vec<Value> {
    let mut entries = items.into_iter().collect::<Vec<_>>();
    entries.sort_by(|a, b| b.1.total.total_cmp(&a.1.total));
    entries
        .into_iter()
        .map(|(key, totals)| json!({(dimension):key,"totals":totals.projection()}))
        .collect()
}

#[derive(Default)]
pub(super) struct Report {
    totals: Totals,
    sums: Bill,
    events: Events,
    agent: BTreeMap<String, Totals>,
    channel: BTreeMap<String, Totals>,
    hourly_messages: [u64; 24],
    hour_tokens: [u64; 24],
    weekday_tokens: [u64; 7],
    daily_messages: BTreeMap<i64, u64>,
    calendar_cost: BTreeMap<i64, Totals>,
    calendar_models: BTreeMap<(i64, String), Totals>,
    durations: u64,
    timed: usize,
    longest: u64,
    counted: usize,
}
impl Report {
    // Calendar facets deliberately retain other days after selecting a date.
    // Query, hour, agent and selected-session boundaries still apply.
    fn add_calendar(&mut self, row: &Row) {
        for (day, value) in &row.bill.daily {
            self.calendar_cost.entry(*day).or_default().add(value);
        }
        for (key, value) in &row.bill.daily_models {
            self.calendar_models
                .entry(key.clone())
                .or_default()
                .add(value);
        }
    }
    fn add(&mut self, r: &Row) {
        let c = &r.bill.calendar;
        self.totals.add(&r.selected);
        self.sums.add(&r.bill);
        self.events.add(&r.events);
        self.agent
            .entry(
                r.view
                    .agent_id
                    .as_deref()
                    .unwrap_or(DEFAULT_AGENT_ID)
                    .to_owned(),
            )
            .or_default()
            .add(&r.bill.totals);
        if let Some(channel) = &r.view.channel {
            self.channel
                .entry(channel.clone())
                .or_default()
                .add(&r.bill.totals);
        }
        let duration = c.duration();
        if duration > 0 {
            self.timed += 1;
            self.durations = self.durations.saturating_add(duration);
            self.longest = self.longest.max(duration);
        }
        if c.first.is_some() {
            self.counted += 1;
        }
        for (&i, b) in &c.slots {
            let day = i / 96;
            let hour = (i / 4 % 24) as usize;
            self.hourly_messages[hour] += b.messages;
            self.hour_tokens[hour] += b.tokens;
            self.weekday_tokens[((day + 4) % 7) as usize] += b.tokens;
            *self.daily_messages.entry(day as i64).or_default() += b.messages;
        }
    }
    fn aggregates(&mut self) -> Value {
        let mut models = self.sums.models.iter().collect::<Vec<_>>();
        models.sort_by(|a, b| {
            b.1.total.total_cmp(&a.1.total).then_with(|| {
                b.1.tokens
                    .iter()
                    .sum::<u64>()
                    .cmp(&a.1.tokens.iter().sum::<u64>())
            })
        });
        let models=models.into_iter().map(|(model,t)|json!({"provider":"openai","model":model,"count":t.requests,"totals":t.projection()})).collect::<Vec<_>>();
        let providers = if self.sums.totals.requests > 0 {
            vec![
                json!({"provider":"openai","count":self.sums.totals.requests,"totals":self.sums.totals.projection()}),
            ]
        } else {
            vec![]
        };
        let mut daily = Vec::new();
        for (date, messages) in &self.daily_messages {
            let mut row = daily_totals(
                *date,
                self.sums.daily.get(date).unwrap_or(&Totals::default()),
            );
            row["messages"] = json!(messages);
            row["errors"] = json!(0);
            row["toolCalls"] = json!(0);
            daily.push(row);
        }
        let cost_daily = self
            .calendar_cost
            .iter()
            .map(|(day, t)| daily_totals(*day, t))
            .collect::<Vec<_>>();
        let mut calendar = self.calendar_models.iter().collect::<Vec<_>>();
        calendar.sort_by(|((da, _), a), ((db, _), b)| {
            da.cmp(db).then_with(|| b.total.total_cmp(&a.total))
        });
        let by_day = calendar
            .into_iter()
            .map(|((date, model), t)| {
                json!({"date":day_label(*date),"provider":"openai","model":model,
                "tokens":t.tokens.iter().sum::<u64>(),"cost":t.total,"count":t.requests})
            })
            .collect::<Vec<_>>();
        let mut result = json!({"sessionCount":self.counted,"messages":self.events.projection(),"daily":daily,
            "costDaily":cost_daily,"modelDaily":by_day,
            "tools":{"totalCalls":0,"uniqueTools":0,"tools":[]},"byProvider":providers,"byModel":models,
            "byAgent":groups(std::mem::take(&mut self.agent),"agentId"),"byChannel":groups(std::mem::take(&mut self.channel),"channel")});
        if self.longest > 0 {
            result["longestSessionDurationMs"] = json!(self.longest);
        }
        result
    }
    pub(super) fn build(rows: &[Row], f: &Filter, capped: bool) -> Value {
        let mut report = Self::default();
        let mut roster = Vec::new();
        let mut table = Totals::default();
        let mut matched = 0;
        let mut selected = HashMap::new();
        let mut scoped = 0;
        let mut sources = 0;
        let mut agents = BTreeMap::new();
        let mut channels = BTreeMap::new();
        let mut models = BTreeMap::new();
        let mut providers = BTreeMap::new();
        for row in rows {
            let c = &row.bill.calendar;
            let key = &row.view.key;
            // A row contributes at most once per value, even when stored
            // attribution and measured provider/model names coincide.
            if f.overview {
                if let Some(agent) = row.view.agent_id.as_deref() {
                    *agents.entry(agent).or_insert(0_usize) += 1;
                }
                if let Some(channel) = row.view.channel.as_deref() {
                    *channels.entry(channel).or_insert(0_usize) += 1;
                }
                for model in row
                    .model
                    .iter()
                    .chain(row.bill.models.keys())
                    .collect::<BTreeSet<_>>()
                {
                    *models.entry(model).or_insert(0_usize) += 1;
                }
                if let Some(provider) = row.provider.as_deref() {
                    *providers.entry(provider).or_insert(0_usize) += 1;
                }
                if !row.bill.models.is_empty() && row.provider.as_deref() != Some("openai") {
                    *providers.entry("openai").or_insert(0_usize) += 1;
                }
            }
            let picked = f.selected_sessions.contains(key);
            if picked {
                sources += 1;
            }
            if !c.hour_selected(&f.selected_hours, row.view.updated_at_ms) || !f.query.admits(row) {
                continue;
            }
            if picked || f.selected_sessions.is_empty() {
                report.add_calendar(row);
            }
            if !c.day_selected(&f.selected_days, row.view.updated_at_ms) {
                continue;
            }
            matched += 1;
            table.add(&row.selected);
            if f.recent.as_ref().is_none_or(|names| names.contains(key)) {
                roster.push(row);
            }
            if !picked && !f.selected_sessions.is_empty() {
                continue;
            }
            if picked {
                selected.insert(key, row);
            }
            scoped += 1;
            report.add(row);
        }
        roster.sort_by(|a, b| f.compare(a, b));
        let sessions = roster
            .iter()
            .skip(f.offset)
            .take(f.limit)
            .map(|r| r.project())
            .collect::<Vec<_>>();
        let now = now_ms();
        let mut result = json!({
            "updatedAt":now,"generatedAtMs":now,"sessionKey":f.key,
            "startDate":f.window.start_date,"endDate":f.window.end_date,
            "range":{"startDate":f.window.start_date,"endDate":f.window.end_date,"days":f.window.days},
            "source":"direct-openai-text-responses","estimate":true,"currency":"USD",
            "coverage":{"lifetime":"current-process","evicted":capped,"retainedInstancesOnly":true,
                "toolInvocationCountsAvailable":false,"errorCountsAvailable":false},
            "totals":report.totals.projection(),
            "aggregates":report.aggregates(),
            "actions":{"allow":report.events.allow,"review":report.events.review,"block":report.events.blocked},
            "count":sessions.len(),"sessions":sessions,"total":roster.len(),"offset":f.offset,
            "hasMore":f.offset.saturating_add(sessions.len())<roster.len()
        });
        if f.overview {
            let picked = f
                .selected_order
                .iter()
                .filter_map(|key| selected.get(key).map(|r| r.project()))
                .collect::<Vec<_>>();
            let mut view = json!({"total":roster.len(),"unfilteredSessionCount":rows.len(),
                "selectedSessionCount":report.counted,"selectedRowCount":scoped,"selectedRows":picked,
                "tableSessionCount":matched,"tableTotals":{"tokens":table.tokens.iter().sum::<u64>(),"cost":table.total,"errors":0},
                "offset":f.offset,"limit":f.limit,"queryWarnings":[],"hourTokens":report.hour_tokens,
                "weekdayTokens":report.weekday_tokens,"hasTimelineData":report.hour_tokens.iter().any(|&n|n>0),
                "durationMs":report.durations,"durationCount":report.timed,
                "hourlyMessages":report.hourly_messages,"hourlyErrors":vec![0;24],
                "filterOptions":{"agent":agents.keys().collect::<Vec<_>>(),"channel":channels.keys().collect::<Vec<_>>(),
                    "provider":providers.keys().collect::<Vec<_>>(),"model":models.keys().collect::<Vec<_>>(),"tool":[]},
                "filterOptionCounts":{"agent":agents,"channel":channels,"provider":providers,"model":models,"tool":{}}});
            if !f.selected_sessions.is_empty() {
                view["selectedUsageComplete"] =
                    json!(!capped && sources == f.selected_sessions.len());
            }
            result["overview"] = view;
        }
        result
    }
}
