//! Config-backed wake-word routing and non-invasive runtime capability reporting.
//! Do not execute probes or inspect a shared upstream state directory here.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

fn empty(req: &RpcRequestFrame) -> bool {
    req.params.is_null() || req.params.as_object().is_some_and(|o| o.is_empty())
}

fn string(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn target(data: &Value) -> Option<Value> {
    if string(&data["mode"]) == Some("current") {
        return Some(json!({"mode":"current"}));
    }
    match (string(&data["agentId"]), string(&data["sessionKey"])) {
        (Some(agent), None) if agent.len() <= 256 => {
            Some(json!({"agentId":normalize_agent_id(agent)}))
        }
        (None, Some(session))
            if session.len() <= 2048 && !session.chars().any(char::is_control) =>
        {
            Some(json!({"sessionKey":session}))
        }
        _ => None,
    }
}
fn trigger(value: &str) -> String {
    static TRIM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[\p{P}\p{S}]+|[\p{P}\p{S}]+$").expect("static wake trigger")
    });
    let text = value.to_lowercase();
    text.split_whitespace()
        .map(|token| TRIM.replace_all(token, ""))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn wake_config(data: &Value) -> Result<Value, &'static str> {
    let default = target(&data["defaultTarget"]).unwrap_or_else(|| json!({"mode":"current"}));
    let mut rules = Vec::new();
    if let Some(raw) = data["routes"].as_array() {
        if raw.len() > 512 {
            return Err("voicewake.routing supports at most 512 rules");
        }
        for route in raw {
            let Some(name) = string(&route["trigger"]) else {
                continue;
            };
            if name.len() > 256 {
                return Err("voicewake trigger exceeds 256 bytes");
            }
            let normalized = trigger(name);
            if normalized.is_empty() {
                continue;
            }
            if let Some(destination) = target(&route["target"]) {
                rules.push(json!({"trigger":normalized,"target":destination}));
            }
        }
    }
    let stamp = data["updatedAtMs"]
        .as_f64()
        .filter(|x| *x > 0.0 && *x <= 9_007_199_254_740_991.)
        .map(|x| x as u64)
        .unwrap_or_default();
    Ok(json!({"config":{"version":1,"defaultTarget":default,"routes":rules,"updatedAtMs":stamp}}))
}

fn capabilities() -> Value {
    // Map the target names to Node's process.platform and process.arch without
    // claiming that a JS engine or inspector is present in a native Rust service.
    let platform = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    };
    let mut target = json!({"platform":platform,"arch":arch});
    if platform == "linux" {
        target["libc"] = json!(if cfg!(target_env = "gnu") {
            "glibc"
        } else if cfg!(target_env = "musl") {
            "musl"
        } else {
            "unknown"
        });
    }
    let absent = |reason: &str| json!({"state":"unavailable","reason":reason});
    let no_js = absent("There is no embedded JavaScript runtime in the Rust gateway.");
    let no_profile = absent("This build exposes no gateway profiler or inspector endpoint.");
    json!({
        "schemaVersion":1,"process":{"kind":"rust","version":env!("CARGO_PKG_VERSION"),"platform":platform,"arch":arch,"flavor":"aot"},
        "build":null,
        "execution":{"profile":"native-rust","dynamicCode":"unavailable"},
        "capabilities":{
            "executableMemory":{"state":"unknown","declaredPolicy":"No JIT required by the Rust gateway.",
                "scope":"this-process","reason":"Host executable-memory policy was not probed."},
            "codeGenerationFromStrings":no_js,"interpreter":no_js,
            "debugger":no_profile,"cpuProfiling":no_profile,"heapSampling":no_profile,"heapSnapshot":no_profile
        },
        "nativeCompatibility":{"inventory":"not-recorded","target":target,"modules":[],"qualification":"unverified",
            "reason":"Compile-time target information is not native plugin or subprocess qualification."}
    })
}

impl RpcDispatcher {
    pub(super) async fn wake_routing(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        if !empty(req) {
            return RpcDispatchOutcome::bad_request("voicewake.routing.get accepts no options");
        }
        let config = self.config.get_snapshot().await;
        match wake_config(&config.config["voicewake"]["routing"]) {
            Ok(value) => RpcDispatchOutcome::Handled(value),
            Err(message) => RpcDispatchOutcome::bad_request(message),
        }
    }
    pub(super) async fn diagnostic_capabilities(
        &self,
        req: &RpcRequestFrame,
    ) -> RpcDispatchOutcome {
        if !empty(req) {
            return RpcDispatchOutcome::bad_request("diagnostics.capabilities accepts no options");
        }
        RpcDispatchOutcome::Handled(capabilities())
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request};
    use super::super::tests::patch_config;
    use super::*;

    #[tokio::test]
    async fn routing_projects_only_valid_targets_in_trigger_priority_order() {
        let rpc = RpcDispatcher::new();
        let method = "voicewake.routing.get";
        assert_eq!(
            read(&rpc, method, json!({})).await,
            json!({"config":{"version":1,"defaultTarget":{"mode":"current"},"routes":[],"updatedAtMs":0}})
        );
        patch_config(&rpc,json!({"voicewake":{"routing":{
            "updatedAtMs":34.9, "ignored":"private", "defaultTarget":{"agentId":" Lab Team "},
            "routes":[{"trigger":"…HéY! 🦞 “One-Plus”   ??", "target":{"sessionKey":" agent:main:dm ","token":"private"}},
                {"trigger":"héy one-plus","target":{"mode":"current","agentId":"private"}},
                {"trigger":"  ","target":{"agentId":"private"}},
                {"trigger":"?","target":{"agentId":"private"}},
                {"trigger":"bad","target":{"agentId":"private","sessionKey":"private"}}]
        }}})).await;
        let out = read(&rpc, method, json!({})).await;
        assert_eq!(
            out,
            json!({"config":{"version":1,"updatedAtMs":34,"defaultTarget":{"agentId":"lab-team"},"routes":[
                {"trigger":"héy one-plus","target":{"sessionKey":"agent:main:dm"}},
                {"trigger":"héy one-plus","target":{"mode":"current"}}
            ]}})
        );
        assert!(wake_config(&json!({"routes":vec![Value::Null;513]})).is_err());
        assert!(wake_config(&json!({"routes":[{"trigger":"x".repeat(257)}]})).is_err());
    }
    #[tokio::test]
    async fn diagnostics_report_this_target_without_probes_or_profile_claims() {
        let rpc = RpcDispatcher::new();
        let out = read(&rpc, "diagnostics.capabilities", json!({})).await;
        assert_eq!(out["schemaVersion"], 1);
        assert_eq!(out["process"]["kind"], "rust");
        assert_eq!(
            out["nativeCompatibility"]["target"]["arch"],
            out["process"]["arch"]
        );
        assert_eq!(out["capabilities"]["executableMemory"]["state"], "unknown");
        assert_eq!(out["capabilities"]["heapSnapshot"]["state"], "unavailable");
        assert_eq!(out["nativeCompatibility"]["qualification"], "unverified");
        for method in ["diagnostics.capabilities", "voicewake.routing.get"] {
            for invalid in [json!({"profile":true}), json!([]), json!(false)] {
                assert!(matches!(
                    request(&rpc, method, invalid).await,
                    RpcDispatchOutcome::Error { code: 400, .. }
                ));
            }
        }
    }
    #[tokio::test]
    async fn startup_metadata_uses_the_same_public_rows_as_model_discovery() {
        let rpc = RpcDispatcher::new();
        let models = read(&rpc, "models.list", json!({"includeDetails":true})).await;
        let meta = read(&rpc, "chat.metadata", json!({})).await;
        assert_eq!(meta["models"], models["models"]);
        let startup = read(
            &rpc,
            "chat.startup",
            json!({"sessionKey":"agent:main:main"}),
        )
        .await;
        assert_eq!(startup["metadata"]["models"], models["models"]);
        assert!(!meta.to_string().contains("fallbackProviders"));
        let astra = meta["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "gpt-6.3-astra")
            .unwrap();
        assert!(astra["thinkingLevels"].is_array());
    }
}

const STABILITY_CAPACITY: usize = 1000;

#[derive(Clone, Copy, serde::Serialize)]
struct Event {
    ts: u64,
    seq: u64,
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none", rename = "durationMs")]
    duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
    outcome: &'static str,
}
#[derive(Default)]
struct Journal {
    records: VecDeque<Event>,
    last: u64,
    dropped: u64,
}

impl Journal {
    fn track(
        &mut self,
        kind: &'static str,
        action: Option<&'static str>,
        duration: Option<u64>,
        outcome: &'static str,
    ) {
        if self.records.len() == STABILITY_CAPACITY {
            self.records.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.last = self.last.saturating_add(1);
        self.records.push_back(Event {
            ts: now_ms(),
            seq: self.last,
            kind,
            duration,
            action,
            outcome,
        });
    }
}
#[derive(Default)]
pub(super) struct Diagnostics {
    // Bounded, non-async critical sections; no request IDs, payloads,
    // session keys, arbitrary method strings or error messages in the ring.
    journal: std::sync::Mutex<Journal>,
    lanes: Mutex<Lanes>,
}
#[derive(Default, Clone)]
struct Lanes {
    scheduler: std::sync::Weak<crate::scheduler::SessionScheduler>,
    chat: std::sync::Weak<local_chat::LocalChat>,
}

impl Diagnostics {
    fn journal(&self) -> std::sync::MutexGuard<'_, Journal> {
        self.journal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    pub(super) fn decision(&self, action: DecisionAction) {
        let action = match action {
            DecisionAction::Allow => "allow",
            DecisionAction::Block => "block",
            DecisionAction::Review => "review",
        };
        self.journal()
            .track("security.event", Some(action), None, "evaluated");
    }
    pub(super) fn rpc(&self, start: std::time::Instant, result: &RpcDispatchOutcome) {
        let outcome = match result {
            RpcDispatchOutcome::Handled(_) => "success",
            RpcDispatchOutcome::Error { .. } => "error",
            RpcDispatchOutcome::NotHandled => "unhandled",
        };
        self.journal().track(
            "gateway.rpc",
            None,
            Some(start.elapsed().as_millis() as u64),
            outcome,
        );
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Query {
    limit: Value,
    since_seq: Value,
    #[serde(rename = "type")]
    kind: Value,
}

fn number(v: &Value, fallback: u64) -> Option<u64> {
    match v {
        Value::Null => Some(fallback),
        Value::String(text) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => {
            text.parse().ok()
        }
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
    .filter(|num| *num <= 9_007_199_254_740_991)
}

impl RpcDispatcher {
    pub(crate) async fn attach_lanes(
        &self,
        scheduler: &Arc<crate::scheduler::SessionScheduler>,
        chat: Option<&Arc<local_chat::LocalChat>>,
    ) {
        *self.diagnostics.lanes.lock().await = Lanes {
            scheduler: Arc::downgrade(scheduler),
            chat: chat.map(Arc::downgrade).unwrap_or_default(),
        };
    }
    pub(super) async fn report_lanes(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        if !empty(req) {
            return RpcDispatchOutcome::bad_request("diagnostics.lanes accepts only empty params");
        }
        let refs = self.diagnostics.lanes.lock().await.clone();
        let Some(scheduler) = refs.scheduler.upgrade() else {
            return RpcDispatchOutcome::Error {
                code: 503,
                message: "no active session scheduler".into(),
                details: None,
            };
        };
        let (main, dynamic) = scheduler.diagnostic_snapshot().await;
        let mut lanes = vec![main];
        if let Some(chat) = refs.chat.upgrade() {
            lanes.push(chat.diagnostic_lane().await);
        }
        RpcDispatchOutcome::Handled(json!({"ts":now_ms(),"lanes":lanes,"dynamic":dynamic,
            "resources":{"runtime":"native-rust","uptimeMs":now_ms().saturating_sub(self.started_at_ms),
                "availableParallelism":std::thread::available_parallelism().ok().map(|v|v.get())}}))
    }

    pub(super) async fn report_stability(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let bad = || RpcDispatchOutcome::bad_request("invalid stability query");
        let Ok(query) = decode_params::<Query>(&req.params) else {
            return bad();
        };
        let Some(limit) =
            number(&query.limit, 50).filter(|v| (1..=STABILITY_CAPACITY as u64).contains(v))
        else {
            return bad();
        };
        let Some(since) = number(&query.since_seq, 0) else {
            return bad();
        };
        let filter = string(&query.kind);
        if !query.kind.is_null() && filter.is_none() {
            return bad();
        }
        let (items, dropped) = {
            let log = self.diagnostics.journal();
            (
                log.records
                    .iter()
                    .filter(|v| v.seq > since && filter.is_none_or(|name| name == v.kind))
                    .copied()
                    .collect::<Vec<_>>(),
                log.dropped,
            )
        };
        let mut counts = std::collections::BTreeMap::new();
        for item in &items {
            *counts.entry(item.kind).or_insert(0_usize) += 1
        }
        let mut report = json!({"generatedAt":cron_v4::iso(now_ms()),"capacity":STABILITY_CAPACITY,
            "count":items.len(),"dropped":dropped,"summary":{"byType":counts},
            "events":&items[items.len().saturating_sub(limit as usize)..]});
        if let (Some(a), Some(b)) = (items.first(), items.last()) {
            report["firstSeq"] = json!(a.seq);
            report["lastSeq"] = json!(b.seq);
        }
        RpcDispatchOutcome::Handled(report)
    }
}

#[cfg(test)]
mod monitoring {
    use super::super::chat_reads::tests::{read, request};
    use super::*;

    #[tokio::test]
    async fn diagnostic_ring_bounds_summaries_and_excludes_identifiers() {
        let rpc = RpcDispatcher::new();
        const METHOD: &str = "diagnostics.stability";
        assert_eq!(read(&rpc, METHOD, json!({})).await["count"], 0);
        for _ in 0..1003 {
            rpc.diagnostics.decision(DecisionAction::Review)
        }
        let _ = request(&rpc, "never-log-me", json!({"token":"never-log-me"})).await;
        let page = read(&rpc, METHOD, json!({"limit":"2"})).await;
        assert!(!page.to_string().contains("never-log-me"));
        assert_eq!(page["firstSeq"], 5);
        assert_eq!(page["lastSeq"], 1004);
        assert_eq!(page["dropped"], 4);
        assert_eq!(page["count"], 1000);
        assert_eq!(page["events"].as_array().unwrap().len(), 2);
        assert_eq!(page["events"][1]["outcome"], "unhandled");
        assert_eq!(page["summary"]["byType"]["security.event"], 999);
        let delta = read(
            &rpc,
            METHOD,
            json!({"sinceSeq":"1001","type":" security.event "}),
        )
        .await;
        assert_eq!(delta["count"], 2);
        assert_eq!(delta["events"][0]["seq"], 1002);
        assert_eq!(delta["events"][1]["action"], "review");
        for p in [
            json!({"limit":0}),
            json!({"limit":1001}),
            json!({"type":" "}),
            json!({"sinceSeq":false}),
            json!({"sinceSeq":-1}),
            json!({"limit":"1.2"}),
        ] {
            assert!(matches!(
                request(&rpc, METHOD, p).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
    }

    #[tokio::test]
    async fn lane_report_tracks_lifecycle_without_retaining_a_listener() {
        use crate::scheduler::{SessionScheduler, SessionSchedulerConfig};
        let rpc = RpcDispatcher::new();
        let scheduler = Arc::new(SessionScheduler::new(SessionSchedulerConfig::new(
            13,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        )));
        rpc.attach_lanes(&scheduler, None).await;
        let report = read(&rpc, "diagnostics.lanes", json!({})).await;
        assert_eq!(report["lanes"][0]["maxConcurrent"], 13);
        assert_eq!(report["lanes"][0]["activeCount"], 0);
        assert!(report["dynamic"].is_null());
        drop(scheduler);
        assert!(matches!(
            request(&rpc, "diagnostics.lanes", json!({})).await,
            RpcDispatchOutcome::Error { code: 503, .. }
        ));
    }
}
