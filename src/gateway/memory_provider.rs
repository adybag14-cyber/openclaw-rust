//! Local implementation of the v2 provider contract. References are scoped
//! to the owning agent and retained content. They are never filesystem paths.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Search {
    version: u8,
    agent_id: Option<String>,
    query: String,
    min_score: Option<f64>,
    max_results: Option<usize>,
    sources: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Reference {
    provider_id: String,
    id: String,
    revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Read {
    version: Option<u8>,
    agent_id: Option<String>,
    reference: Reference,
    from: Option<usize>,
    lines: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Health {
    version: Option<u8>,
    agent_id: Option<String>,
}

const PROVIDER: &str = "rust-local";

fn envelope(agent: &str, mut result: Value) -> RpcDispatchOutcome {
    result["version"] = json!(2);
    result["providerId"] = json!(PROVIDER);
    result["agentId"] = json!(agent);
    RpcDispatchOutcome::Handled(result)
}

impl RpcDispatcher {
    async fn memory_owner(&self, agent: Option<&str>) -> Result<String, RpcDispatchOutcome> {
        let owner = self.discovery_agent(agent).await?;
        self.sync_memory_runtime_from_config()
            .await
            .map_err(|_| RpcDispatchOutcome::internal_error("memory runtime unavailable"))?;
        Ok(owner)
    }

    pub(super) async fn search_v2(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let params = match session_ops::parse::<Search>(req) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let query = params.query.trim();
        if params.version != 2
            || query.is_empty()
            || query.chars().count() > 6000
            || params.max_results == Some(0)
            || params
                .min_score
                .is_some_and(|s| !s.is_finite() || !(0.0..=1.0).contains(&s))
            || params.sources.as_ref().is_some_and(|list| {
                list.is_empty()
                    || list
                        .iter()
                        .any(|s| !matches!(s.as_str(), "sessions" | "memory"))
            })
        {
            return RpcDispatchOutcome::bad_request("invalid provider search or bounds");
        }
        let owner = match self.memory_owner(params.agent_id.as_deref()).await {
            Ok(id) => id,
            Err(e) => return e,
        };
        let sessions = params
            .sources
            .as_ref()
            .is_none_or(|v| v.iter().any(|s| s == "sessions"));
        let unsupported = params
            .sources
            .as_ref()
            .is_some_and(|v| v.iter().any(|s| s == "memory"));
        let limit = params.max_results.unwrap_or(20).min(50);
        let mut hits = if sessions {
            match self
                .memory
                .provider_hits(&owner, query, limit + 1, params.min_score)
                .await
            {
                Some(v) => v,
                None => return RpcDispatchOutcome::bad_request("memory is disabled"),
            }
        } else {
            if !self.memory.provider_enabled().await {
                return RpcDispatchOutcome::bad_request("memory is disabled");
            }
            Vec::new()
        };
        let partial = unsupported || hits.len() > limit;
        hits.truncate(limit);
        let mut result = json!({"hits":hits,"coverage":if partial{"partial"}else{"complete"}});
        if unsupported {
            result["warning"] = json!("Only retained session text is indexed");
        }
        envelope(&owner, result)
    }

    pub(super) async fn get_v2(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match session_ops::parse::<Read>(req) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let r = p.reference;
        if p.version.unwrap_or(2) != 2
            || p.from == Some(0)
            || p.lines == Some(0)
            || r.id.trim().is_empty()
            || r.id.len() > 256
            || r.provider_id.trim().is_empty()
            || r.provider_id.len() > 128
            || r.revision
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || s.len() > 128)
            || req.params["reference"]
                .get("revision")
                .is_some_and(Value::is_null)
        {
            return RpcDispatchOutcome::bad_request("invalid memory reference or line range");
        }
        let owner = match self.memory_owner(p.agent_id.as_deref()).await {
            Ok(id) => id,
            Err(e) => return e,
        };
        if r.provider_id != PROVIDER {
            return envelope(&owner, json!({"status":"not_found"}));
        }
        match self
            .memory
            .provider_read(
                &owner,
                &r.id,
                r.revision.as_deref(),
                p.from.unwrap_or(1),
                p.lines.unwrap_or(200),
            )
            .await
        {
            None => RpcDispatchOutcome::bad_request("memory is disabled"),
            Some(v) => envelope(&owner, v),
        }
    }

    pub(super) async fn health_v2(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match session_ops::parse::<Health>(req) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if p.version.unwrap_or(2) != 2 {
            return RpcDispatchOutcome::bad_request("unsupported memory version");
        }
        let agent = match self.discovery_agent(p.agent_id.as_deref()).await {
            Ok(id) => id,
            Err(e) => return e,
        };
        let result = if self.sync_memory_runtime_from_config().await.is_err() {
            json!({"status":"unavailable","message":"memory runtime unavailable"})
        } else if self.memory.provider_enabled().await {
            json!({"status":"ready","details":{"sources":["sessions"],"maxResults":50,"maxLines":500}})
        } else {
            json!({"status":"unavailable","message":"memory is disabled"})
        };
        envelope(&agent, result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request};
    use super::super::tests::patch_config;
    use super::*;

    async fn provider() -> RpcDispatcher {
        let rpc = RpcDispatcher::new();
        patch_config(&rpc,json!({"memory":{"enabled":true,"zvecStorePath":"memory://session-search","graphStorePath":"memory://search-graph"}})).await;
        rpc.sync_memory_runtime_from_config().await.unwrap();
        for (key, text) in [
            (
                "agent:main:dm:private-key",
                "Evening tide\namber beacon\nlast line",
            ),
            (
                "agent:other:dm:another-private-key",
                "Evening tide orange-marker",
            ),
            ("agent:main:other", "Evening tide green"),
        ] {
            rpc.memory
                .remember(MemoryRememberInput {
                    session_key: key.into(),
                    source: "agent.user".into(),
                    request_id: Some("secret-request-id".into()),
                    text: text.into(),
                    at_ms: None,
                })
                .await
                .unwrap();
        }
        rpc
    }

    #[tokio::test]
    async fn scoped_search_and_line_reads_never_accept_paths_or_cross_agent_records() {
        let rpc = provider().await;
        let health = read(&rpc, "memory.status", json!({})).await;
        assert_eq!(health["status"], "ready");
        let page = read(
            &rpc,
            "memory.search",
            json!({"version":2,"query":"evening tide","sources":["sessions"],"minScore":0}),
        )
        .await;
        assert_eq!(page["version"], 2);
        assert_eq!(page["providerId"], "rust-local");
        assert_eq!(page["coverage"], "complete");
        let rows = page["hits"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for hidden in [
            "orange-marker",
            "secret-request",
            "private-key",
            "memory://",
            "agent:main",
        ] {
            assert!(!page.to_string().contains(hidden));
        }
        let reference = rows
            .iter()
            .find(|row| row["excerpt"].as_str().unwrap().contains("amber"))
            .unwrap()["reference"]
            .clone();
        let wrong = rpc
            .memory
            .provider_read("other", reference["id"].as_str().unwrap(), None, 1, 1)
            .await
            .unwrap();
        assert_eq!(wrong, json!({"status":"not_found"}));
        let result = read(
            &rpc,
            "memory.get",
            json!({"reference":reference,"from":2,"lines":1}),
        )
        .await;
        assert_eq!(result["status"], "ok");
        assert_eq!(result["text"], "amber beacon");
        assert_eq!(result["lines"], 1);
        assert_eq!(result["nextFrom"], 3);
        assert_eq!(result["reference"], reference);
        let last = read(
            &rpc,
            "memory.get",
            json!({"from":result["nextFrom"],"reference":reference}),
        )
        .await;
        assert_eq!(last["text"], "last line");
        assert_eq!(last["truncated"], false);
        assert!(last.get("nextFrom").is_none());
        for (field, value) in [
            ("providerId", "another-provider"),
            ("revision", "stale"),
            ("id", "../unrelated"),
        ] {
            let mut bad = reference.clone();
            bad[field] = json!(value);
            assert_eq!(
                read(&rpc, "memory.get", json!({"reference":bad})).await["status"],
                "not_found"
            );
        }
        let partial = read(
            &rpc,
            "memory.search",
            json!({"version":2,"query":"evening tide","maxResults":1,"minScore":0}),
        )
        .await;
        assert_eq!(partial["coverage"], "partial");
        assert_eq!(partial["hits"].as_array().unwrap().len(), 1);
        let files = read(
            &rpc,
            "memory.search",
            json!({"version":2,"sources":["memory"],"query":"evening tide"}),
        )
        .await;
        assert_eq!(files["hits"], json!([]));
        assert_eq!(files["coverage"], "partial");
        patch_config(&rpc, json!({"memory":{"enabled":false}})).await;
        assert_eq!(
            read(&rpc, "memory.status", json!({})).await["status"],
            "unavailable"
        );
        assert!(matches!(
            request(&rpc, "memory.get", json!({"reference":reference})).await,
            RpcDispatchOutcome::Error { .. }
        ));
    }

    #[tokio::test]
    async fn invalid_provider_inputs_fail_closed() {
        let rpc = provider().await;
        let reference = json!({"id":"x","providerId":"rust-local"});
        for (method, args) in [
            ("memory.status", json!({"agentId":"unknown"})),
            ("memory.status", json!({"version":1})),
            ("memory.status", json!({"agentId":null})),
            ("memory.get", json!({"reference":{"id":"x"}})),
            ("memory.get", json!({"reference":reference,"lines":0})),
            ("memory.get", json!({"reference":reference,"from":-1})),
            (
                "memory.get",
                json!({"reference":{"id":"x","providerId":"p","revision":null}}),
            ),
            ("memory.get", json!({"path":"sessions/file"})),
            (
                "memory.search",
                json!({"version":2,"query":"x","sources":[]}),
            ),
            (
                "memory.search",
                json!({"version":2,"query":"x","maxResults":0}),
            ),
            (
                "memory.search",
                json!({"version":2,"query":"x","sources":["private"]}),
            ),
            (
                "memory.search",
                json!({"version":2,"query":"x","cursor":"bad"}),
            ),
            ("memory.search", json!({"version":2,"query":"  "})),
        ] {
            assert!(matches!(
                request(&rpc, method, args).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
    }
}
