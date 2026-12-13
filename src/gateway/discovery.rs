//! Operator-facing discovery for the local Rust runtime only.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchParams {
    query: String,
    agent_id: Option<String>,
    max_results: Option<usize>,
    min_score: Option<f64>,
    version: Option<u8>,
}

impl RpcDispatcher {
    pub(super) async fn discovery_agent(
        &self,
        agent: Option<&str>,
    ) -> Result<String, RpcDispatchOutcome> {
        self.sync_agents_runtime_from_config()
            .await
            .map_err(|_| RpcDispatchOutcome::internal_error("agent runtime unavailable"))?;
        let snapshot = self.agents.list().await;
        let id = agent.unwrap_or(&snapshot.default_id);
        if !is_valid_agent_id(id)
            || !snapshot
                .agents
                .iter()
                .any(|a| a.id.eq_ignore_ascii_case(id))
        {
            return Err(RpcDispatchOutcome::bad_request("unknown agentId"));
        }
        Ok(id.to_ascii_lowercase())
    }

    pub(super) async fn handle_memory_search(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        if req.params.get("version").and_then(Value::as_u64) == Some(2) {
            return self.search_v2(req).await;
        }
        let p = match decode_params::<SearchParams>(&req.params) {
            Ok(p) => p,
            Err(err) => {
                return RpcDispatchOutcome::bad_request(format!("invalid memory.search: {err}"))
            }
        };
        let query = p.query.trim();
        if query.is_empty()
            || query.chars().count() > 6000
            || p.min_score
                .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
            || req
                .params
                .as_object()
                .is_some_and(|o| o.values().any(Value::is_null))
        {
            return RpcDispatchOutcome::bad_request("invalid memory search query or bounds");
        }
        if p.version.unwrap_or(1) != 1 {
            return RpcDispatchOutcome::bad_request("local memory supports versions 1 and 2");
        }
        let agent = match self.discovery_agent(p.agent_id.as_deref()).await {
            Ok(id) => id,
            Err(err) => return err,
        };
        if self.sync_memory_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("memory runtime unavailable");
        }
        let Some(results) = self
            .memory
            .search_agent(&agent, query, p.max_results.unwrap_or(20), p.min_score)
            .await
        else {
            return RpcDispatchOutcome::bad_request("memory is disabled");
        };
        RpcDispatchOutcome::Handled(json!({
            "agentId":agent,"provider":"rust-local","searchMode":"hybrid","results":results
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request};
    use super::super::tests::patch_config;
    use super::*;

    async fn fixture(rpc: &RpcDispatcher, key: &str, text: &str) {
        rpc.memory
            .remember(MemoryRememberInput {
                session_key: key.into(),
                source: "agent.user".into(),
                text: text.into(),
                request_id: Some("private-request".into()),
                at_ms: None,
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn memory_search_reads_retained_agent_text_without_raw_paths_or_other_agents() {
        let rpc = RpcDispatcher::new();
        patch_config(
            &rpc,
            json!({"memory":{
                "enabled":true,"zvecStorePath":"memory://new-vectors",
                "graphStorePath":"memory://new-graph"
            }}),
        )
        .await;
        rpc.sync_memory_runtime_from_config().await.unwrap();
        fixture(
            &rpc,
            "agent:main:webchat:dm:session-42",
            "The tide clock is blue",
        )
        .await;
        fixture(&rpc, "agent:other:main", "The tide clock is private").await;
        fixture(&rpc, "agent::main", "private malformed key tide clock").await;
        let result = read(
            &rpc,
            "memory.search",
            json!({"query":"tide clock","maxResults":40,"minScore":0.1}),
        )
        .await;
        assert_eq!(result["agentId"], "main");
        assert_eq!(result["results"].as_array().unwrap().len(), 1);
        let hit = &result["results"][0];
        assert_eq!(hit["snippet"], "The tide clock is blue");
        assert_eq!(hit["source"], "sessions");
        assert!(hit["path"].as_str().unwrap().starts_with("sessions/"));
        for secret in ["private", "session-42", "webchat", "zvec", "graph"] {
            assert!(!result.to_string().contains(secret), "{secret}");
        }
        for data in [
            json!({"query":" "}),
            json!({"query":"tide","agentId":"other"}),
            json!({"query":"tide","version":3}),
            json!({"query":"tide","minScore":2}),
            json!({"query":"tide","agentId":null}),
        ] {
            assert!(matches!(
                request(&rpc, "memory.search", data).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        patch_config(&rpc, json!({"memory":{"enabled":false}})).await;
        assert!(matches!(
            request(&rpc, "memory.search", json!({"query":"tide"})).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
    }
}

// src/plugins/contracts/catalog-thinking-profiles.contract.test.ts at both
// upstream pins. These are presentation choices, not account availability.
pub(super) const OPENAI_PROFILES: &[(&str, &[&str])] = &[
    ("gpt-6.3-astra", &["low", "medium", "high", "xhigh", "max"]),
    (
        "gpt-6.2-astra",
        &["minimal", "low", "medium", "high", "xhigh", "max"],
    ),
    (
        "gpt-6.2-sol",
        &["minimal", "low", "medium", "high", "xhigh", "max"],
    ),
    (
        "gpt-6.1-terra",
        &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
    ),
];

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    agent_id: Option<String>,
    session_key: Option<String>,
    provider: Option<String>,
    include_details: Option<bool>,
    include_default_models: bool,
    include_provider_capabilities: bool,
    prepared_only: bool,
    refresh: bool,
    view: CatalogView,
}

#[derive(Deserialize, Default, Copy, Clone)]
#[serde(rename_all = "kebab-case")]
enum CatalogView {
    #[default]
    Default,
    All,
    Configured,
    ProviderConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Effective {
    session_key: String,
    agent_id: Option<String>,
}

pub(super) fn allowed_definitions(
    policy: &ToolRuntimePolicyConfig,
    provider: &str,
    model: &str,
) -> Vec<Value> {
    let matcher = crate::security::tool_policy::ToolPolicyMatcher::new(policy.clone());
    openai_agent_tool_definitions()
        .into_iter()
        .filter(|tool| {
            tool.pointer("/function/name")
                .and_then(Value::as_str)
                .is_some_and(|name| matcher.allows(name, Some(provider), Some(model)))
        })
        .collect()
}

impl RpcDispatcher {
    /// The pre-v4 CLI exposes its failover chain. It is not a field of
    /// ModelChoiceSchema, and never belongs in the strict v4 wire response.
    pub(crate) fn public_model_catalog(mut result: Value) -> Value {
        if let Some(rows) = result.get_mut("models").and_then(Value::as_array_mut) {
            for row in rows {
                if let Some(fields) = row.as_object_mut() {
                    fields.remove("fallbackProviders");
                }
            }
        }
        result
    }

    pub(super) async fn handle_models_list(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let params = match decode_params::<Catalog>(&req.params) {
            Ok(v) => v,
            Err(err) => {
                return RpcDispatchOutcome::bad_request(format!(
                    "invalid models.list params: {err}"
                ))
            }
        };
        if params.prepared_only && params.refresh
            || params
                .provider
                .as_ref()
                .is_some_and(|p| p.trim().is_empty())
            || req
                .params
                .as_object()
                .is_some_and(|o| o.values().any(Value::is_null))
        {
            return RpcDispatchOutcome::bad_request(
                "invalid models.list bounds or refresh combination",
            );
        }
        let scoped = if let Some(key) = &params.session_key {
            match super::chat_reads::selected_agent(Some(key), params.agent_id.as_deref()) {
                Ok(id) => Some(id),
                Err(err) => return RpcDispatchOutcome::bad_request(err),
            }
        } else {
            params.agent_id
        };
        if let Some(id) = scoped {
            if let Err(err) = self.discovery_agent(Some(&id)).await {
                return err;
            }
        }
        // Re-read the current local config on every request. The Rust backend
        // never contacts a remote provider simply to display this catalog.
        let snapshot = self.config.get_snapshot().await;
        let mut entries = match params.view {
            CatalogView::Default | CatalogView::All => self
                .models
                .resolve_catalog_for_listing(Some(&snapshot.config)),
            CatalogView::Configured => model_catalog_from_config(&snapshot.config),
            CatalogView::ProviderConfig => model_catalog_from_provider_entries(&snapshot.config),
        };
        if let Some(provider) = params.provider {
            let provider = normalize_provider_id(&provider);
            entries.retain(|m| m.provider.eq_ignore_ascii_case(&provider));
        }
        ModelRegistry::sort_models(&mut entries);
        let modern = req.params.as_object().is_some_and(|p| !p.is_empty());
        let mut models = Vec::with_capacity(entries.len());
        for entry in entries {
            let mut m = json!(entry);
            if entry.provider == "openai" && params.include_details != Some(false) {
                if let Some((_, levels)) = OPENAI_PROFILES.iter().find(|(id, _)| *id == entry.id) {
                    m["thinkingLevels"] = json!(levels
                        .iter()
                        .map(|id| json!({"id":id,"label":id}))
                        .collect::<Vec<_>>());
                    m["thinkingDefault"] = json!("medium");
                }
            }
            if modern {
                if let Some(fields) = m.as_object_mut() {
                    fields.remove("fallbackProviders");
                }
            }
            if params.include_details == Some(false) {
                m = json!({"id":entry.id,"name":entry.name,"provider":entry.provider});
            }
            models.push(m);
        }
        let mut payload = json!({"models":models});
        if params.include_default_models {
            // No separate automatic utility runtime in this local backend.
            payload["defaultModels"] = json!({"automaticUtilityModel":null});
        }
        if params.include_provider_capabilities {
            // A local config row alone is not a successful provider probe.
            payload["providerOutcomes"] = json!([]);
        }
        RpcDispatchOutcome::Handled(payload)
    }

    pub(super) async fn handle_tools_effective(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let params = match decode_params::<Effective>(&req.params) {
            Ok(v) => v,
            Err(err) => {
                return RpcDispatchOutcome::bad_request(format!(
                    "invalid tools.effective params: {err}"
                ))
            }
        };
        let agent = match super::chat_reads::selected_agent(
            Some(&params.session_key),
            params.agent_id.as_deref(),
        ) {
            Ok(id) => id,
            Err(err) => return RpcDispatchOutcome::bad_request(err),
        };
        if let Err(err) = self.discovery_agent(Some(&agent)).await {
            return err;
        }
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session runtime unavailable");
        }
        let key = canonicalize_session_key(&params.session_key);
        let state = self.sessions.model_runtime_state(&key).await;
        let snapshot = self.config.get_snapshot().await;
        let config = &snapshot.config;
        let primary =
            ModelRegistry::primary_model_from_catalog(&self.models.resolve_catalog(Some(config)));
        let model = state
            .as_ref()
            .and_then(|s| s.model_override.as_deref())
            .unwrap_or(&primary.id);
        let provider = state
            .as_ref()
            .and_then(|s| s.provider_override.as_deref())
            .unwrap_or(&primary.provider);
        let policy = resolve_tool_runtime_policy_config(config);
        let profile = policy
            .profile
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("full");
        let available = allowed_definitions(&policy, provider, model);
        let mut tools = Vec::new();
        let mut diagnostics = Vec::new();
        for spec in TOOLS_CATALOG_CORE_ENTRIES {
            let row = available
                .iter()
                .find(|v| v.pointer("/function/name").and_then(Value::as_str) == Some(spec.id));
            let runtime_only = matches!(spec.id, "routines" | "wasm");
            let (status, kind, label) = if let Some(row) = row {
                let raw = row
                    .pointer("/function/description")
                    .and_then(Value::as_str)
                    .unwrap_or(spec.description);
                tools.push(json!({
                    "id":spec.id,"source":"core","label":spec.label,"description":spec.description,
                    "rawDescription":raw
                }));
                (
                    "available",
                    "runtime",
                    "Included in the local model tool definitions",
                )
            } else if runtime_only {
                (
                    "unavailable",
                    "runtime",
                    "Not advertised by the model tool loop",
                )
            } else {
                (
                    "excluded",
                    "deny",
                    "Excluded by the local tool or provider policy",
                )
            };
            diagnostics.push(
                json!({"id":spec.id,"status":status,"reasons":[{"kind":kind,"label":label}]}),
            );
        }
        RpcDispatchOutcome::Handled(json!({
            "agentId":agent,"profile":profile,
            "groups":[{"id":"core","source":"core","label":"Core","tools":tools}],
            "notices":[{"id":"local-policy","severity":"info","message":"Local model tools before failover; live permissions and runtime checks still apply."}],
            "toolAccess":{"checked":"local-config","profiles":[{"profile":profile,"source":"local","active":true}],"tools":diagnostics}
        }))
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::super::chat_reads::tests::{read, request};
    use super::super::tests::patch_config;
    use super::*;

    #[tokio::test]
    async fn configured_views_and_tool_policy_follow_the_model_loop() {
        let rpc = RpcDispatcher::new();
        patch_config(&rpc,json!({
            "models":{"catalog":[{"id":"private-config","provider":"sample","name":"Sample runtime","contextWindow":8192}]},
            "security":{"tool_runtime_policy":{"profile":"full","allow":["read","write","edit"],"deny":["edit"],
                "byProvider":{"sample":{"deny":["write"]}}}}
        })).await;
        let configured = read(
            &rpc,
            "models.list",
            json!({"view":"configured","provider":"sample","preparedOnly":true}),
        )
        .await;
        assert_eq!(configured["models"].as_array().unwrap().len(), 1);
        assert_eq!(configured["models"][0]["id"], "private-config");
        let all=read(&rpc,"models.list",json!({"view":"all","includeDetails":true,"includeDefaultModels":true,"includeProviderCapabilities":true})).await;
        assert!(all["models"].as_array().unwrap().len() > 4);
        assert!(all["models"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v.get("fallbackProviders").is_none()));
        let model = all["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "gpt-6.3-astra")
            .unwrap();
        assert_eq!(model["thinkingDefault"], "medium");
        assert_eq!(model["thinkingLevels"][4]["id"], "max");
        let legacy = read(&rpc, "models.list", json!({})).await;
        let public = RpcDispatcher::public_model_catalog(legacy);
        assert!(!public.to_string().contains("fallbackProviders"));
        let key = "agent:main:session:diagnostic";
        read(
            &rpc,
            "sessions.create",
            json!({"key":key,"model":"sample/private-config","thinkingLevel":"max"}),
        )
        .await;
        let catalog = read(&rpc, "tools.catalog", json!({"agentId":"main"})).await;
        let effective = read(&rpc, "tools.effective", json!({"sessionKey":key})).await;
        let tools = effective["groups"][0]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1, "{effective}");
        assert_eq!(tools[0]["id"], "read");
        let snapshot = rpc.config.get_snapshot().await;
        let defs = allowed_definitions(
            &resolve_tool_runtime_policy_config(&snapshot.config),
            "sample",
            "private-config",
        );
        assert_eq!(defs.len(), tools.len());
        assert_eq!(defs[0]["function"]["name"], tools[0]["id"]);
        println!(
            "discovery-fixture:{}",
            json!([all, configured, catalog, effective])
        );
    }

    #[tokio::test]
    async fn invalid_model_and_tool_scope_requests_fail_closed() {
        let rpc = RpcDispatcher::new();
        for (method, data) in [
            ("models.list", json!({"preparedOnly":true,"refresh":true})),
            ("models.list", json!({"view":"secret"})),
            ("models.list", json!({"agentId":"absent"})),
            ("models.list", json!({"provider":" "})),
            ("models.list", json!({"provider":null})),
            (
                "models.list",
                json!({"sessionKey":"main","agentId":"other"}),
            ),
            ("tools.effective", json!({"sessionKey":""})),
            (
                "tools.effective",
                json!({"sessionKey":"main","agentId":"other"}),
            ),
            (
                "tools.effective",
                json!({"sessionKey":"main","allow":["write"]}),
            ),
        ] {
            assert!(
                matches!(
                    request(&rpc, method, data).await,
                    RpcDispatchOutcome::Error { code: 400, .. }
                ),
                "{method}"
            );
        }
    }
}
