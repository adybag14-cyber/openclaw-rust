//! v4 browse/read for the flat in-memory document store. Disk workspaces
//! deliberately stay outside this interface: listing their roots would
//! expose arbitrary host paths beyond the bootstrap-file permission model.
use super::*;

const PREVIEW: usize = 256 * 1024;
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Directory {
    agent_id: String,
    path: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Preview {
    agent_id: String,
    path: String,
}

impl RpcDispatcher {
    pub(super) async fn browse_workspace(
        &self,
        req: &RpcRequestFrame,
        get: bool,
    ) -> RpcDispatchOutcome {
        let (agent, path, offset, limit) = if get {
            let item = match session_ops::parse::<Preview>(req) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if !is_allowed_agent_file_name(&item.path) {
                return RpcDispatchOutcome::bad_request("expected a workspace document name");
            }
            (item.agent_id, Some(item.path), 0, 1)
        } else {
            let dir = match session_ops::parse::<Directory>(req) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if !matches!(dir.path.as_deref(), None | Some("" | ".")) || dir.limit == Some(0) {
                return RpcDispatchOutcome::bad_request(
                    "expected a root listing and a positive limit",
                );
            }
            (
                dir.agent_id,
                None,
                dir.offset.unwrap_or(0),
                dir.limit.unwrap_or(250).min(500),
            )
        };
        let agent = match self.discovery_agent(Some(&agent)).await {
            Ok(id) => id,
            Err(e) => return e,
        };
        let state = self.agents.state.lock().await;
        let Some(entry) = state.entries.get(&agent) else {
            return RpcDispatchOutcome::not_found("unknown agent");
        };
        if !agent_workspace_is_memory(&entry.workspace) {
            return RpcDispatchOutcome::bad_request(
                "this view supports in-memory workspace documents only",
            );
        }
        if let Some(name) = path {
            let Some(file) = entry.files.get(&name) else {
                return RpcDispatchOutcome::not_found("workspace document not found");
            };
            if file.content.len() > PREVIEW || file.content.contains('\0') {
                return RpcDispatchOutcome::bad_request("document is too large or not text");
            }
            return RpcDispatchOutcome::Handled(json!({"agentId":agent,"file":{
                "name":name,"path":name,"updatedAtMs":file.updated_at_ms,"size":file.content.len(),
                "mimeType":"text/plain","encoding":"utf8","content":file.content
            }}));
        }
        let mut rows = entry
            .files
            .iter()
            .filter(|(name, _)| is_allowed_agent_file_name(name))
            .collect::<Vec<_>>();
        rows.sort_unstable_by_key(|(name, _)| (name.to_ascii_lowercase(), *name));
        let total = rows.len();
        let offset = offset.min(total);
        let entries=rows.into_iter().skip(offset).take(limit).map(|(name,file)|
            json!({"name":name,"path":name,"kind":"file","updatedAtMs":file.updated_at_ms,"size":file.content.len()})
        ).collect::<Vec<_>>();
        RpcDispatchOutcome::Handled(
            json!({"agentId":agent,"path":"","entries":entries,"totalEntries":total,"offset":offset}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request};
    use super::super::tests::patch_config;
    use super::*;
    const LIST: &str = "agents.workspace.list";
    const GET: &str = "agents.workspace.get";
    #[tokio::test]
    async fn bootstrap_documents_are_rooted_paged_and_bounded() {
        let rpc = RpcDispatcher::new();
        let initial = read(&rpc, LIST, json!({"agentId":"main"})).await;
        assert_eq!(initial["totalEntries"], 0);
        for (n, c) in [("USER.md", "résumé"), ("AGENTS.md", "workspace rules")] {
            read(
                &rpc,
                "agents.files.set",
                json!({"agentId":"main","name":n,"content":c}),
            )
            .await;
        }
        let page = read(&rpc, LIST, json!({"agentId":"main","limit":1,"offset":1})).await;
        assert_eq!(page["totalEntries"], 2);
        assert_eq!(page["entries"][0]["name"], "USER.md");
        assert_eq!(page["entries"][0]["size"], "résumé".len());
        assert!(!page.to_string().contains("résumé"));
        let doc = read(&rpc, GET, json!({"agentId":"main","path":"USER.md"})).await;
        assert_eq!(doc["file"]["content"], "résumé");
        assert!(!doc.to_string().contains("memory://"));
        println!("workspace-fixture:{}", json!([initial, page, doc]));
        for bad in [
            "",
            "..",
            "../USER.md",
            "sub/USER.md",
            "..\\USER.md",
            "/USER.md",
            "C:\\USER.md",
            "USER.md:alt",
            "USER.md\0",
        ] {
            assert!(matches!(
                request(&rpc, GET, json!({"agentId":"main","path":bad})).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        for args in [
            json!({"agentId":"unknown"}),
            json!({"agentId":"main","path":".."}),
            json!({"agentId":"main","limit":0}),
            json!({"agentId":null}),
        ] {
            assert!(matches!(
                request(&rpc, LIST, args).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        read(
            &rpc,
            "agents.files.set",
            json!({"agentId":"main","name":"TOOLS.md","content":"a".repeat(PREVIEW+1)}),
        )
        .await;
        assert!(matches!(
            request(&rpc, GET, json!({"agentId":"main","path":"TOOLS.md"})).await,
            RpcDispatchOutcome::Error { .. }
        ));
        patch_config(
            &rpc,
            json!({"agents":{"list":[{"id":"main","workspace":"disk-preview-denied"}]}}),
        )
        .await;
        assert!(matches!(
            request(&rpc, LIST, json!({"agentId":"main"})).await,
            RpcDispatchOutcome::Error { .. }
        ));
    }
}
