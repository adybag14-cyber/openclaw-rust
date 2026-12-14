//! Bind the v4 file browser to an existing local chat's in-memory agent
//! workspace. There is deliberately no path fallback to a local disk, device,
//! worktree, remote agent, or arbitrary transcript attachment.
use super::*;
use sha2::{Digest, Sha256};

const MAX_BYTES: usize = 256 * 1024;
const MAX_PATHS: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct List {
    session_key: String,
    agent_id: Option<String>,
    path: Option<String>,
    search: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Get {
    session_key: String,
    agent_id: Option<String>,
    path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Stat {
    session_key: String,
    agent_id: Option<String>,
    files: Vec<Reference>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Set {
    session_key: String,
    agent_id: Option<String>,
    path: String,
    content: String,
    expected_hash: String,
    expected_source: Option<Value>,
}

enum Operation {
    List(String),
    Get(String),
    Stat(Vec<Reference>),
    Set(Set),
}
type Checked<T> = Result<T, RpcDispatchOutcome>;

fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("expected a supported local workspace request")
}
fn text_ok(text: &str) -> bool {
    text.len() <= MAX_BYTES && !text.contains('\0')
}
fn digest(body: &str) -> String {
    format!("{:x}", Sha256::digest(body.as_bytes()))
}

fn decode(req: &RpcRequestFrame) -> Checked<(String, Operation)> {
    use session_ops::parse;
    let session = |key: &str, agent: Option<&str>| {
        local_chat::check_agent(key, agent).map_err(RpcDispatchOutcome::bad_request)
    };
    match normalize(&req.method).as_str() {
        "sessions.files.list" => {
            let p = parse::<List>(req)?;
            if !matches!(p.path.as_deref(), None | Some("" | "."))
                || p.search
                    .as_ref()
                    .is_some_and(|s| s.len() > 512 || s.chars().any(char::is_control))
            {
                return Err(invalid());
            }
            Ok((
                session(&p.session_key, p.agent_id.as_deref())?,
                Operation::List(p.search.unwrap_or_default().trim().to_lowercase()),
            ))
        }
        "sessions.files.get" => {
            let p = parse::<Get>(req)?;
            if !is_allowed_agent_file_name(&p.path) {
                return Err(invalid());
            }
            Ok((
                session(&p.session_key, p.agent_id.as_deref())?,
                Operation::Get(p.path),
            ))
        }
        "sessions.files.set" => {
            let p = parse::<Set>(req)?;
            if !is_allowed_agent_file_name(&p.path)
                || !text_ok(&p.content)
                || p.expected_hash.len() != 64
                || !p
                    .expected_hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(invalid());
            }
            Ok((
                session(&p.session_key, p.agent_id.as_deref())?,
                Operation::Set(p),
            ))
        }
        "sessions.files.stat" => {
            let p = parse::<Stat>(req)?;
            if !(1..=MAX_PATHS).contains(&p.files.len())
                || p.files.iter().any(|r| !is_allowed_agent_file_name(&r.path))
            {
                return Err(invalid());
            }
            Ok((
                session(&p.session_key, p.agent_id.as_deref())?,
                Operation::Stat(p.files),
            ))
        }
        _ => Err(invalid()),
    }
}

fn file_record(file: &AgentFileState, path: &str, session: &str, include: bool) -> Value {
    let kind = if file.last_writer.as_deref() == Some(session) {
        "modified"
    } else {
        "read"
    };
    let mut out = json!({"path":path,"name":path,"workspacePath":path,"missing":false,"kind":kind,
        "size":file.content.len(),"updatedAtMs":file.updated_at_ms,"mimeType":"text/markdown"});
    if include {
        out["hash"] = json!(digest(&file.content));
        out["content"] = json!(file.content);
        out["contentEncoding"] = json!("utf8");
        out["previewKind"] = json!("text");
    }
    out
}

fn view(agent: &AgentEntry, key: &str, id: &str, query: &str) -> Value {
    let mut rows = agent
        .files
        .iter()
        .filter(|(name, _)| is_allowed_agent_file_name(name) && name.to_lowercase().contains(query))
        .collect::<Vec<_>>();
    rows.sort_unstable_by_key(|(name, _)| (name.to_lowercase(), *name));
    let mut modified = Vec::new();
    let mut entries = Vec::new();
    for (name, file) in rows {
        let mut entry = json!({"name":name,"path":name,"kind":"file","size":file.content.len(),"updatedAtMs":file.updated_at_ms});
        if file.last_writer.as_deref() == Some(id) {
            entry["sessionKind"] = json!("modified");
            modified.push(file_record(file, name, id, false));
        }
        entries.push(entry);
    }
    let mut browser = json!({"path":"","entries":entries,"truncated":false});
    if !query.is_empty() {
        browser["search"] = json!(query);
    }
    json!({"sessionKey":key,"gitCheckout":false,"files":modified,"browser":browser})
}

impl RpcDispatcher {
    pub(super) async fn session_files(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        match self.local_document(req).await {
            Ok(value) => RpcDispatchOutcome::Handled(value),
            Err(err) => err,
        }
    }

    async fn local_document(&self, req: &RpcRequestFrame) -> Checked<Value> {
        let (key, op) = decode(req)?;
        self.sync_session_runtime_from_config()
            .await
            .map_err(|_| RpcDispatchOutcome::internal_error("session store unavailable"))?;
        self.sync_agents_runtime_from_config()
            .await
            .map_err(|_| RpcDispatchOutcome::internal_error("workspace unavailable"))?;
        // Keep the selected session and agent fixed until the compare-and-swap
        // is complete. No caller-supplied directory is ever dereferenced.
        let config = self.config.state.lock().await;
        if config.config.pointer("/agents/ownership").is_some()
            || config
                .config
                .pointer("/gateway/roles/definitions")
                .is_some()
        {
            return Err(invalid());
        }
        let expected = agent_state_from_config(&config.config);
        let runtime = self.sessions.runtime.lock().await;
        let selected = session_runtime_config_from_config(&config.config).store_path;
        if runtime.store_path != selected.as_deref().unwrap_or(SESSION_STORE_PATH) {
            return Err(invalid());
        }
        let sessions = self.sessions.entries.lock().await;
        let session = sessions
            .get(&key)
            .filter(|s| s.exec_node.is_none() && s.agent_id.as_deref() == Some(DEFAULT_AGENT_ID))
            .ok_or_else(|| RpcDispatchOutcome::not_found("local session not found"))?;
        let id = &session.session_id;
        let mut agents = self.agents.state.lock().await;
        let agent = agents
            .entries
            .get_mut(DEFAULT_AGENT_ID)
            .filter(|a| {
                agent_workspace_is_memory(&a.workspace)
                    && expected
                        .entries
                        .get(DEFAULT_AGENT_ID)
                        .is_some_and(|e| e.workspace == a.workspace)
            })
            .ok_or_else(invalid)?;
        let workspace_id = digest(&json!([agent.id, agent.workspace, id]).to_string());
        let source = json!({"workspaceId":workspace_id,"root":null,"fileRoot":null});
        let missing = || RpcDispatchOutcome::not_found("workspace document not found");
        let path = match op {
            Operation::List(query) => return Ok(view(agent, &key, id, &query)),
            Operation::Stat(files) => {
                let items = files
                    .into_iter()
                    .map(|r| {
                        let status = if agent.files.contains_key(&r.path) {
                            "file"
                        } else {
                            "missing"
                        };
                        json!({"path":r.path,"status":status})
                    })
                    .collect::<Vec<_>>();
                return Ok(json!({"sessionKey":key,"files":items}));
            }
            Operation::Get(path) => path,
            Operation::Set(update) => {
                let file = agent.files.get_mut(&update.path).ok_or_else(missing)?;
                if !text_ok(&file.content)
                    || update
                        .expected_source
                        .as_ref()
                        .is_some_and(|prior| prior != &source)
                    || digest(&file.content) != update.expected_hash
                {
                    return Err(RpcDispatchOutcome::bad_request(
                        "workspace or file changed; reopen before saving",
                    ));
                }
                file.content = update.content;
                file.updated_at_ms = now_ms();
                file.last_writer = Some(id.clone());
                update.path
            }
        };
        let file = agent.files.get(&path).ok_or_else(missing)?;
        if !text_ok(&file.content) {
            return Err(invalid());
        }
        Ok(json!({"sessionKey":key,"source":source,"file":file_record(file,&path,id,true)}))
    }
}
#[cfg(test)]
mod tests {
    use super::super::{
        chat_reads::tests::{read, request},
        tests::patch_config,
    };
    use super::*;
    const LIST: &str = "sessions.files.list";
    const GET: &str = "sessions.files.get";
    const SET: &str = "sessions.files.set";
    const STAT: &str = "sessions.files.stat";

    async fn seeded() -> RpcDispatcher {
        let r = RpcDispatcher::new();
        read(&r, "sessions.create", json!({"key":"main"})).await;
        read(
            &r,
            "agents.files.set",
            json!({"agentId":"main","name":"USER.md","content":"café"}),
        )
        .await;
        r
    }

    #[tokio::test]
    async fn browser_and_cas_are_bound_to_a_live_session_and_agent_workspace() {
        let r = seeded().await;
        let list = read(
            &r,
            LIST,
            json!({"sessionKey":"main","path":"","search":"user"}),
        )
        .await;
        assert_eq!(list["browser"]["entries"][0]["size"], 5);
        assert!(!list.to_string().contains("café"));
        let file = read(&r, GET, json!({"sessionKey":"main","path":"USER.md"})).await;
        assert_eq!(file["file"]["content"], "café");
        assert_eq!(
            file["file"]["hash"],
            "850f7dc43910ff890f8879c0ed26fe697c93a067ad93a7d50f466a7028a9bf4e"
        );
        let stat = read(
            &r,
            STAT,
            json!({"sessionKey":"main","files":[{"path":"USER.md"},{"path":"AGENTS.md"}]}),
        )
        .await;
        assert_eq!(stat["files"][0]["status"], "file");
        assert_eq!(stat["files"][1]["status"], "missing");
        let args = json!({"sessionKey":"main","path":"USER.md","content":"posted","expectedSource":file["source"],"expectedHash":file["file"]["hash"]});
        let (one, two) = tokio::join!(request(&r, SET, args.clone()), request(&r, SET, args));
        let updated = match (one, two) {
            (RpcDispatchOutcome::Handled(row), RpcDispatchOutcome::Error { .. })
            | (RpcDispatchOutcome::Error { .. }, RpcDispatchOutcome::Handled(row)) => row,
            bad => panic!("exactly one writer must win: {bad:?}"),
        };
        assert_eq!(updated["file"]["kind"], "modified");
        let browser = read(&r, LIST, json!({"sessionKey":"main"})).await;
        assert_eq!(browser["files"][0]["name"], "USER.md");
        assert!(browser["files"][0].get("content").is_none());
        assert!(!browser.to_string().contains("memory://"));
        let doc = read(
            &r,
            "agents.workspace.get",
            json!({"agentId":"main","path":"USER.md"}),
        )
        .await;
        assert_eq!(doc["file"]["content"], "posted");
        r.sessions.reset("agent:main:main", "reset".into()).await;
        let stale = json!({"sessionKey":"main","path":"USER.md","content":"discard","expectedSource":updated["source"],"expectedHash":updated["file"]["hash"]});
        assert!(matches!(
            request(&r, SET, stale).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert_eq!(
            read(&r, LIST, json!({"sessionKey":"main"})).await["files"],
            json!([])
        );
        assert_eq!(
            read(&r, GET, json!({"sessionKey":"main","path":"USER.md"})).await["file"]["content"],
            "posted"
        );
        println!(
            "documents-fixture:{}",
            json!([list, file, stat, updated, browser])
        );
    }

    #[tokio::test]
    async fn nonlocal_roots_redirects_and_unapproved_paths_fail_closed() {
        let r = seeded().await;
        for (method, params) in [
            (LIST, json!({"sessionKey":"agent:main:session:missing"})),
            (LIST, json!({"sessionKey":"main","agentId":"other"})),
            (LIST, json!({"sessionKey":"main","path":".."})),
            (GET, json!({"sessionKey":"main","path":"../USER.md"})),
            (
                GET,
                json!({"sessionKey":"main","path":"USER.md","messageEntryId":"attachment"}),
            ),
            (
                STAT,
                json!({"sessionKey":"main","files":[{"path":"USER.md"},{"path":"C:\\secret"}]}),
            ),
            (
                STAT,
                json!({"sessionKey":"main","files":vec![json!({"path":"USER.md"});65]}),
            ),
            (
                SET,
                json!({"sessionKey":"main","path":"USER.md","content":"x".repeat(MAX_BYTES+1),"expectedHash":digest("café")}),
            ),
            (
                SET,
                json!({"sessionKey":"main","path":"USER.md","content":"\0","expectedHash":digest("café")}),
            ),
        ] {
            assert!(matches!(
                request(&r, method, params).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        patch_config(
            &r,
            json!({"agents":{"defaults":{"workspace":"memory://changed"}}}),
        )
        .await;
        assert_eq!(
            read(&r, LIST, json!({"sessionKey":"main"})).await["browser"]["entries"],
            json!([])
        );
        patch_config(
            &r,
            json!({"agents":{"defaults":{"workspace":"disk-disabled-for-test"}}}),
        )
        .await;
        assert!(matches!(
            request(&r, LIST, json!({"sessionKey":"main"})).await,
            RpcDispatchOutcome::Error { .. }
        ));
    }
}
