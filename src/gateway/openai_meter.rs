//! Local, bounded statistics from direct text responses only. This meter
//! never reads credentials, conversations, system prompts or tool results.
mod sessions;
use super::*;
pub(super) use sessions::Scope;
use std::collections::BTreeMap;

const KEEP: usize = 8192;
const MILLION: f64 = 1_000_000.0;

#[derive(Default)]
pub(super) struct Meter {
    ledger: Mutex<Ledger>,
}
#[derive(Default)]
struct Ledger {
    entries: VecDeque<Entry>,
    capped: bool,
}
struct Entry {
    at_ms: u64,
    agent: String,
    tag: [u8; 32],
    model: String,
    value: Totals,
}

#[derive(Default, Clone, Debug)]
struct Totals {
    requests: u64,
    measured: u64,
    unmeasured_cache: u64,
    missing: u64,
    reported: u64,
    tokens: [u64; 4],
    costs: [f64; 4],
    total: f64,
}

impl Totals {
    fn add(&mut self, source: &Self) {
        self.requests += source.requests;
        self.measured += source.measured;
        self.unmeasured_cache += source.unmeasured_cache;
        self.missing += source.missing;
        self.reported += source.reported;
        for i in 0..4 {
            self.tokens[i] += source.tokens[i];
            self.costs[i] += source.costs[i];
        }
        self.total += source.total;
    }

    fn projection(&self) -> Value {
        let [input, output, cache_read, cache_write] = self.tokens;
        let [ci, co, cr, cw] = self.costs;
        json!({
            "requests":self.requests,"providerReportedCostEntries":self.reported,"missingCostEntries":self.missing,
            "input":input,"output":output,"cacheRead":cache_read,"cacheWrite":cache_write,
            "totalTokens":input+output+cache_read+cache_write,"cacheUnmeasuredInput":self.unmeasured_cache,
            "inputCost":ci,"outputCost":co,"cacheReadCost":cr,"cacheWriteCost":cw,
            "totalCost":self.total
        })
    }
}

// USD per million input, output, cache read and cache write tokens in the
// pinned OpenClaw plugin snapshot. Whole-request pricing, not incremental.
fn rates(model: &str, prompt: u64, tier: &str) -> Option<[f64; 4]> {
    let base = match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => [8.0, 40.0, 0.4, 10.0],
        "gpt-6.2-sol" | "gpt-6.1-sol" => [2.0, 10.0, 0.1, 2.5],
        "gpt-6-astra" => [10.0, 50.0, 1.0, 12.5],
        "gpt-6.1-terra" => [1.0, 5.0, 0.05, 1.25],
        "gpt-6-sol" => [2.0, 10.0, 0.2, 2.5],
        "gpt-6-luna" => [0.1, 0.5, 0.01, 0.125],
        _ => return None,
    };
    let tier_factor = match tier {
        "default" | "auto" => 1.0,
        "priority" | "fast" => 2.0,
        "flex" => 0.5,
        _ => return None,
    };
    let [a, b, c, d] = base;
    let chosen = if prompt > 272_000 {
        [a * 2.0, b * 1.5, c * 2.0, d * 2.0]
    } else {
        base
    };
    Some(chosen.map(|n| n * tier_factor))
}

fn observe(model: &str, requested: &str, response: &Value) -> Totals {
    let usage = &response["usage"];
    let mut totals = Totals {
        requests: 1,
        missing: 1,
        ..Default::default()
    };
    let reported = usage["cost"]
        .as_f64()
        .filter(|v| (0.0..=1_000_000.0).contains(v))
        .filter(|_| usage["is_byok"] != true);
    if let Some(cost) = reported {
        totals.total = cost;
        totals.reported = 1;
        totals.missing = 0;
    }
    let (prompt, completion, detail) = if usage.get("input_tokens").is_some() {
        (
            &usage["input_tokens"],
            &usage["output_tokens"],
            &usage["input_tokens_details"],
        )
    } else {
        (
            &usage["prompt_tokens"],
            &usage["completion_tokens"],
            &usage["prompt_tokens_details"],
        )
    };
    let (Some(prompt), Some(output)) = (prompt.as_u64(), completion.as_u64()) else {
        return totals;
    };
    if prompt > 10_000_000
        || output > 10_000_000
        || usage
            .get("total_tokens")
            .is_some_and(|n| n.as_u64() != Some(prompt + output))
    {
        return totals;
    }
    let cache_read = detail
        .get("cached_tokens")
        .or_else(|| usage.get("cached_tokens"));
    let cache_write = detail
        .get("cache_write_tokens")
        .or_else(|| detail.get("cache_creation_input_tokens"))
        .or_else(|| usage.get("cache_creation_input_tokens"));
    let (Some(read), Some(write)) = (
        cache_read.map_or(Some(0), Value::as_u64),
        cache_write.map_or(Some(0), Value::as_u64),
    ) else {
        return totals;
    };
    let Some(input) = prompt.checked_sub(read).and_then(|n| n.checked_sub(write)) else {
        return totals;
    };
    totals.measured = 1;
    if cache_read.is_none() {
        totals.unmeasured_cache = input;
    }
    totals.tokens = [input, output, read, write];
    let served = response
        .get("service_tier")
        .map_or(Some(requested), Value::as_str);
    let Some(prices) = served.and_then(|tier| rates(model, prompt, tier)) else {
        return totals;
    };
    totals.costs = std::array::from_fn(|i| totals.tokens[i] as f64 * prices[i] / MILLION);
    if reported.is_none() {
        totals.total = totals.costs.iter().sum();
    }
    totals.missing = 0;
    totals
}

impl Meter {
    pub(super) async fn record(&self, scope: &Scope, model: &str, tier: &str, response: &Value) {
        self.push(Entry {
            at_ms: now_ms(),
            agent: scope.agent.clone(),
            tag: scope.tag,
            model: model.into(),
            value: observe(model, tier, response),
        })
        .await
    }
    #[cfg(test)]
    async fn insert(&self, day: i64, agent: &str, value: Totals) {
        self.push(Entry {
            at_ms: day as u64 * 86_400_000,
            agent: agent.into(),
            tag: [0; 32],
            model: "fixture".into(),
            value,
        })
        .await;
    }
    async fn push(&self, item: Entry) {
        let mut ledger = self.ledger.lock().await;
        if ledger.entries.len() == KEEP {
            ledger.entries.pop_front();
            ledger.capped = true;
        }
        ledger.entries.push_back(item);
    }
    pub(super) async fn report(&self, window: &UsageWindow, scope: Option<&str>) -> Value {
        let ledger = self.ledger.lock().await;
        let mut sum = Totals::default();
        let mut days = BTreeMap::<i64, Totals>::new();
        for entry in &ledger.entries {
            let day = (entry.at_ms / 86_400_000) as i64;
            if day < window.start_day
                || day > window.end_day
                || scope.is_some_and(|agent| agent != entry.agent)
            {
                continue;
            }
            sum.add(&entry.value);
            days.entry(day).or_default().add(&entry.value);
        }
        let capped = ledger.capped;
        drop(ledger);
        let daily = days
            .iter()
            .map(|(&day, totals)| {
                let mut row = totals.projection();
                let (y, m, d) = civil_from_days(day);
                row["date"] = json!(format!("{y:04}-{m:02}-{d:02}"));
                row
            })
            .collect::<Vec<_>>();
        let totals = sum.projection();
        json!({
            "updatedAtMs":now_ms(),
            "source":"direct-openai-text-responses","currency":"USD","estimate":true,
            "coverage":{"lifetime":"current-process","maxResponses":KEEP,"evicted":capped,
                "scope":if scope.is_some(){"agent"}else{"all"},"agentId":scope,
                "pricing":"openclaw-v2026.12.10","bucket":"UTC"},
            "range":{"startDate":window.start_date,"endDate":window.end_date,"days":window.days},
            "days":window.days,"daily":daily,
            "tokens":{"total":totals["totalTokens"],"input":totals["input"],"output":totals["output"],
                "cacheRead":totals["cacheRead"],"cacheWrite":totals["cacheWrite"]},
            "summary":totals,"totals":totals
        })
    }
}

impl RpcDispatcher {
    pub(super) async fn cost_summary(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match decode_params::<UsageCostParams>(&req.params) {
            Ok(v) => v,
            Err(_) => return RpcDispatchOutcome::bad_request("invalid usage.cost params"),
        };
        if p.agent_scope.as_deref().is_some_and(|v| v != "all")
            || (p.agent_scope.is_some() && p.agent_id.is_some())
            || p.mode.as_deref().is_some_and(|v| v != "utc")
            || p.days.is_some_and(|days| !(1..=3660).contains(&days))
            || [p.start_date.as_deref(), p.end_date.as_deref()]
                .into_iter()
                .flatten()
                .any(|v| parse_date_to_days(v).is_none())
        {
            return RpcDispatchOutcome::bad_request(
                "invalid agent scope, day count or UTC date range",
            );
        }
        let scope = if p.agent_scope.is_some() {
            None
        } else {
            let id = p.agent_id.as_deref().unwrap_or(DEFAULT_AGENT_ID);
            if !is_valid_agent_id(id) {
                return RpcDispatchOutcome::bad_request("invalid agentId");
            }
            Some(id.to_ascii_lowercase())
        };
        let window = resolve_usage_window(p.start_date, p.end_date, p.days);
        let mut report = self.openai_meter.report(&window, scope.as_deref()).await;
        // Security action counts predate per-request model statistics.
        // They are not tokens and are not rebucketed by the price range.
        let action = self.sessions.usage_totals_for(scope.as_deref()).await;
        report["actions"] = json!({"allow":action.allowed_count,"review":action.review_count,
            "block":action.blocked_count,"scope":"retained-session-counters"});
        RpcDispatchOutcome::Handled(report)
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request};
    use super::*;
    fn sample(prompt: u64, tier: &str) -> Value {
        json!({"service_tier":tier,"usage":{
            "input_tokens":prompt,"input_tokens_details":{"cached_tokens":150,"cache_write_tokens":50},
            "output_tokens":100,"total_tokens":prompt+100
        }})
    }

    #[test]
    fn price_uses_served_tier_and_cached_input_to_select_the_whole_request() {
        let mut fixtures = Vec::new();
        for (model, _) in openai_direct::PROFILES {
            for prompt in [272_000, 272_001] {
                for tier in ["default", "priority"] {
                    let observed = observe(model, "default", &sample(prompt, tier));
                    assert_eq!(observed.missing, 0);
                    assert_eq!(observed.tokens, [prompt - 200, 100, 150, 50]);
                    fixtures.push(json!({"model":model,"tier":tier,"prompt":prompt,"observed":observed.projection()}));
                }
            }
        }
        let normal = observe("gpt-6.3-astra", "priority", &sample(272_000, "default"));
        let fast = observe("gpt-6.3-astra", "default", &sample(272_001, "fast"));
        assert_eq!(normal.costs, [2.1744, 0.004, 0.00006, 0.0005]);
        assert_eq!(fast.costs, [8.697632, 0.012, 0.00024, 0.002]);
        println!("price-fixture:{}", json!(fixtures));
    }

    #[test]
    fn chat_usage_is_not_an_action_count_and_provided_cost_is_not_marked_up() {
        let mut r = json!({"usage":{
            "prompt_tokens":1000,"completion_tokens":10,"total_tokens":1010,
            "prompt_tokens_details":{"cached_tokens":100,"cache_creation_input_tokens":20}
        }});
        let measured = observe("gpt-6.2-sol", "priority", &r);
        assert_eq!(measured.tokens, [880, 10, 100, 20]);
        assert!((measured.total - 0.00384).abs() < 1e-10);
        r["usage"]["cost"] = json!(0.123);
        let reported = observe("gpt-6.2-sol", "priority", &r);
        assert_eq!(reported.total, 0.123);
        assert_eq!(reported.reported, 1);
        for bad in [
            json!({}),
            json!({"usage":{"input_tokens":100}}),
            json!({"usage":{"input_tokens":1,"output_tokens":3,"total_tokens":5}}),
            json!({"usage":{"input_tokens":1,"output_tokens":3,"input_tokens_details":{"cached_tokens":9}}}),
            json!({"usage":{"prompt_tokens":1,"completion_tokens":3,"cached_tokens":u64::MAX}}),
            sample(272_001, "unknown"),
        ] {
            let value = observe("gpt-6.3-astra", "default", &bad);
            assert_eq!(value.missing, 1);
            assert_eq!(value.total, 0.0);
        }
    }

    #[tokio::test]
    async fn usage_windows_scope_to_a_single_agent_and_report_eviction() {
        let rpc = RpcDispatcher::new();
        let day = parse_date_to_days("2026-12-10").unwrap();
        for (offset, agent, prompt) in [
            (0, "main", 1000),
            (0, "other", 500),
            (1, "main", 2000),
            (30, "main", 999),
        ] {
            rpc.openai_meter
                .insert(
                    day + offset,
                    agent,
                    observe("gpt-6.3-astra", "default", &sample(prompt, "default")),
                )
                .await;
        }
        let mut params = json!({"startDate":"2026-12-10","endDate":"2026-12-11"});
        let main = read(&rpc, "usage.cost", params.clone()).await;
        assert_eq!(main["tokens"]["total"], 3200);
        assert_eq!(main["totals"]["totalTokens"], 3200);
        assert_eq!(main["daily"][0]["date"], "2026-12-10");
        assert_eq!(main["daily"][1]["date"], "2026-12-11");
        assert_eq!(main["daily"][0]["input"], 800);
        params["agentScope"] = json!("all");
        let all = read(&rpc, "usage.cost", params.clone()).await;
        assert_eq!(all["tokens"]["total"], 3800);
        params["agentId"] = json!("other");
        assert!(matches!(
            request(&rpc, "usage.cost", params.clone()).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        params.as_object_mut().unwrap().remove("agentScope");
        let other = read(&rpc, "usage.cost", params).await;
        assert_eq!(other["tokens"]["total"], 600);
        for invalid in [
            json!({"days":0}),
            json!({"days":u32::MAX}),
            json!({"startDate":"2026-02-30"}),
            json!({"endDate":"2026-2é-1"}),
            json!({"agentScope":"unknown"}),
            json!({"mode":"local"}),
        ] {
            assert!(matches!(
                request(&rpc, "usage.cost", invalid).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        for _ in 0..KEEP {
            rpc.openai_meter
                .insert(day, "main", Totals::default())
                .await
        }
        let capped = read(
            &rpc,
            "usage.cost",
            json!({"startDate":"2026-12-10","endDate":"2026-12-11"}),
        )
        .await;
        assert_eq!(capped["coverage"]["evicted"], true);
        assert_eq!(capped["tokens"]["total"], 0);
    }
}
