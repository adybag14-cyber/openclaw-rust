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

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Preview {
    session_key: String,
    agent_id: Option<String>,
    path: String,
    html: String,
    #[serde(rename = "allowScripts")]
    _allow_scripts: Option<bool>,
}

enum Operation {
    Preview(Preview),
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
                Operation::List(p.search.unwrap_or_default()),
            ))
        }
        "sessions.files.preview" => {
            let p = parse::<Preview>(req)?;
            if !is_allowed_agent_file_name(&p.path) || !text_ok(&p.html) {
                return Err(invalid());
            }
            Ok((
                session(&p.session_key, p.agent_id.as_deref())?,
                Operation::Preview(p),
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
    // Search only narrows the browser. A session's modified files still drive
    // its separate activity panel even if there are no matching names.
    // JS trims BOM, but not the Unicode next-line separator (U+0085).
    let query =
        query.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    // The local allowlist is ASCII, already NFC. Preserve the original query
    // in the response, and do not change document identifiers.
    let folded = query.to_lowercase().replace('ς', "σ");
    let mut rows = agent
        .files
        .iter()
        .filter(|(name, _)| is_allowed_agent_file_name(name))
        .collect::<Vec<_>>();
    // Reproduce lowercase-first for memory.md and MEMORY.md, the only two
    // case variants of an allowed file. This is not general ICU collation.
    rows.sort_unstable_by_key(|(name, _)| (name.to_ascii_lowercase(), std::cmp::Reverse(*name)));
    let mut modified = Vec::new();
    let mut entries = Vec::new();
    for (name, file) in rows {
        let written = file.last_writer.as_deref() == Some(id);
        if written {
            modified.push(file_record(file, name, id, false));
        }
        if !name.to_ascii_lowercase().contains(&folded) {
            continue;
        }
        let mut entry = json!({"name":name,"path":name,"kind":"file","size":file.content.len(),"updatedAtMs":file.updated_at_ms});
        if written {
            entry["sessionKind"] = json!("modified");
        }
        entries.push(entry);
    }
    // There are at most nine names, below both upstream list and search
    // caps. Like the upstream browser, omit truncated on a complete result.
    let mut browser = json!({"path":"","entries":entries});
    if !query.is_empty() {
        browser["search"] = json!(query);
    }
    json!({"sessionKey":key,"gitCheckout":false,"files":modified,"browser":browser})
}

// Bootstrap documents are local in-memory text, never file-system paths.
// The same receipt binds compare-and-swap, last-writer attribution and
// browser relevance; a reused session id in another store is not the writer.
fn source_receipt(store: &str, agent: &AgentEntry, row: &SessionEntry) -> String {
    digest(
        &json!([
            "local-document-v2",
            store,
            agent.id,
            agent.workspace,
            row.key,
            row.session_id
        ])
        .to_string(),
    )
}

pub(super) fn live(row: &SessionEntry, key: &str) -> bool {
    let local = parse_session_key(key);
    row.key == key
        && !row.session_id.is_empty()
        && row.agent_id.as_deref() == Some(DEFAULT_AGENT_ID)
        && row.kind == local.kind
        && (row.channel == local.channel || row.channel.as_deref() == Some("webchat"))
        && row.exec_node.is_none()
        && row.spawned_by.is_none()
        && row.spawn_depth.unwrap_or_default() == 0
        && !row.sidebar.archived()
        && row.last_to.is_none()
        && row.last_account_id.is_none()
        && row.last_thread_id.is_none()
}

// One explicitly supported CSP envelope with an attribute-free, bounded
// text/formatting grammar. A closed positive grammar, not an HTML sanitizer.
// Nothing outside that exact subset is returned for rendering (even with
// allowScripts=true). It produces no external, sandbox, or release grant.
const HEAD: &str = concat!(
    r#"<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content=""#,
    "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'none'; ",
    "font-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
    r#""></head><body>"#
);
const FOOT: &str = "</body></html>";

fn admitted_html(input: &str) -> bool {
    if !text_ok(input)
        || input
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return false;
    }
    let Some(mut rest) = input.strip_prefix(HEAD).and_then(|s| s.strip_suffix(FOOT)) else {
        return false;
    };
    let mut open = Vec::new();
    let mut count = 0;
    while let Some((_, tail)) = rest.split_once('<') {
        let Some((tag, next)) = tail.split_once('>') else {
            return false;
        };
        rest = next;
        count += 1;
        if count > 4096 {
            return false;
        }
        if let Some(end) = tag.strip_prefix('/') {
            if open.pop() != Some(end) {
                return false;
            }
        } else {
            match tag {
                "br" | "hr" => {}
                "p" | "strong" | "em" | "code" | "pre" | "ul" | "ol" | "li" | "blockquote"
                | "div" | "span" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                    if open.len() < 32 =>
                {
                    open.push(tag)
                }
                _ => return false,
            }
        }
    }
    open.is_empty()
}

fn preview(agent: &AgentEntry, request: Preview) -> Checked<Value> {
    let file = agent
        .files
        .get(&request.path)
        .ok_or_else(|| RpcDispatchOutcome::not_found("workspace document not found"))?;
    if !text_ok(&file.content) || request.html != file.content {
        return Err(RpcDispatchOutcome::bad_request(
            "workspace document changed; reopen before previewing",
        ));
    }
    if admitted_html(&request.html) {
        Ok(json!({"status":"ready","html":request.html,"omitted":0}))
    } else {
        Ok(json!({"status":"unsupported","html":"","omitted":0}))
    }
}

impl RpcDispatcher {
    pub(crate) async fn session_files(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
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
            .filter(|s| live(s, &key))
            .ok_or_else(|| RpcDispatchOutcome::not_found("local session not found"))?;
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
        let workspace_id = source_receipt(&runtime.store_path, agent, session);
        let source = json!({"workspaceId":workspace_id,"root":null,"fileRoot":null});
        let missing = || RpcDispatchOutcome::not_found("workspace document not found");
        let path = match op {
            Operation::Preview(request) => return preview(agent, request),
            Operation::List(query) => return Ok(view(agent, &key, &workspace_id, &query)),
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
                file.last_writer = Some(workspace_id.clone());
                update.path
            }
        };
        let file = agent.files.get(&path).ok_or_else(missing)?;
        if !text_ok(&file.content) {
            return Err(invalid());
        }
        Ok(
            json!({"sessionKey":key,"source":source,"file":file_record(file,&path,&workspace_id,true)}),
        )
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

    #[test]
    fn activity_is_independent_of_browser_search_and_never_exposes_other_writes() {
        let mut agent = default_agent_entry("main");
        for (name, text, session) in [
            ("USER.md", "café", Some("ours")),
            ("MEMORY.md", "aa", None),
            ("memory.md", "b", Some("other")),
            ("AGENTS.md", "ccc", None),
            ("not-listed", "private", Some("ours")),
        ] {
            agent.files.insert(
                name.to_owned(),
                AgentFileState {
                    content: text.to_owned(),
                    last_writer: session.map(str::to_owned),
                    updated_at_ms: 1_800_000_000_000,
                },
            );
        }
        let cases = [
            "",
            "  MeMoRY  ",
            "\u{feff}UseR.md\u{a0}",
            "No Such File",
            "   ",
            ".mD",
            "\u{3c2}",
            "\u{85}USER.md",
        ];
        let results = cases.map(|term| view(&agent, "main", "ours", term));
        for result in &results {
            assert_eq!(result["files"].as_array().unwrap().len(), 1);
            assert_eq!(result["files"][0]["path"], "USER.md");
            assert!(result["files"][0].get("content").is_none());
            assert!(result["browser"].get("truncated").is_none());
            let encoded = result.to_string();
            for hidden in ["café", "not-listed", "private", "ours", "other"] {
                assert!(!encoded.contains(hidden));
            }
        }
        let pair = &results[1]["browser"];
        assert_eq!(pair["search"], "MeMoRY");
        assert_eq!(pair["entries"].as_array().unwrap().len(), 2);
        assert_eq!(pair["entries"][0]["name"], "memory.md");
        assert_eq!(pair["entries"][1]["name"], "MEMORY.md");
        assert!(pair["entries"][0].get("sessionKind").is_none());
        assert_eq!(results[2]["browser"]["search"], "UseR.md");
        assert_eq!(
            results[2]["browser"]["entries"][0]["sessionKind"],
            "modified"
        );
        assert_eq!(results[3]["browser"]["entries"], json!([]));
        assert_eq!(results[0], results[4]);
        assert_eq!(
            results[5]["browser"]["entries"],
            results[0]["browser"]["entries"]
        );
        assert_eq!(results[6]["browser"]["entries"], json!([]));
        assert_eq!(results[7]["browser"]["entries"], json!([]));
        assert_eq!(results[7]["browser"]["search"], "\u{85}USER.md");
        println!("file-browser-fixture:{}", json!(results));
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

    const PREVIEW: &str = "sessions.files.preview";

    #[tokio::test]
    async fn source_and_write_relevance_do_not_cross_copied_session_stores() {
        let tmp = std::env::temp_dir().join(format!(
            "session-file-proof-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir(&tmp).unwrap();
        let one = tmp.join("one.json");
        let two = tmp.join("two.json");
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, json!({"session":{"storePath":one}})).await;
        read(&rpc, "sessions.create", json!({"key":"main"})).await;
        read(
            &rpc,
            "agents.files.set",
            json!({"agentId":"main","name":"USER.md","content":"one"}),
        )
        .await;
        let query = json!({"sessionKey":"main","path":"USER.md"});
        let before = read(&rpc, GET, query.clone()).await;
        let edited=read(&rpc,SET,json!({"sessionKey":"main","path":"USER.md",
            "expectedSource":before["source"],"expectedHash":before["file"]["hash"],"content":"two"})).await;
        assert_eq!(edited["file"]["kind"], "modified");
        std::fs::copy(&one, &two).unwrap();
        patch_config(&rpc, json!({"session":{"storePath":two}})).await;
        let reopened = read(&rpc, GET, query.clone()).await;
        assert_eq!(reopened["file"]["content"], "two");
        assert_ne!(reopened["source"], edited["source"]);
        assert_eq!(reopened["file"]["kind"], "read");
        assert_eq!(
            read(&rpc, LIST, json!({"sessionKey":"main"})).await["files"],
            json!([])
        );
        let stale = json!({"sessionKey":"main","path":"USER.md","content":"discard",
            "expectedSource":edited["source"],"expectedHash":edited["file"]["hash"]});
        assert!(matches!(
            request(&rpc, SET, stale).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert_eq!(read(&rpc, GET, query).await, reopened);
        drop(rpc);
        for file in [one, two] {
            std::fs::remove_file(file).unwrap();
        }
        std::fs::remove_dir(tmp).unwrap();
    }

    #[tokio::test]
    async fn scope_is_checked_for_every_operation_before_accessing_the_workspace() {
        let r = seeded().await;
        let name = "agent:main:main";
        let original = r.sessions.entries.lock().await.get(name).unwrap().clone();
        let reference = read(&r, GET, json!({"sessionKey":"main","path":"USER.md"})).await;
        for index in 0..=10 {
            let mut changed = original.clone();
            match index {
                0 => changed.key = "agent:main:session:elsewhere".into(),
                1 => changed.channel = Some("shared".into()),
                2 => changed.last_thread_id = Some("shared".into()),
                3 => changed.last_account_id = Some("someone".into()),
                4 => changed.last_to = Some("recipient".into()),
                5 => changed.exec_node = Some("remote".into()),
                6 => changed.spawned_by = Some("parent".into()),
                7 => changed.sidebar.archive(true, 1),
                8 => changed.session_id.clear(),
                9 => changed.spawn_depth = Some(1),
                _ => changed.kind = SessionKind::Group,
            }
            r.sessions.entries.lock().await.insert(name.into(), changed);
            for (method, p) in [
                (LIST, json!({"sessionKey":"main"})),
                (GET, json!({"sessionKey":"main","path":"USER.md"})),
                (
                    STAT,
                    json!({"sessionKey":"main","files":[{"path":"USER.md"}]}),
                ),
                (
                    SET,
                    json!({"sessionKey":"main","path":"USER.md","content":"unwanted","expectedHash":reference["file"]["hash"]}),
                ),
                (
                    PREVIEW,
                    json!({"sessionKey":"main","path":"USER.md","html":"café"}),
                ),
            ] {
                assert!(
                    r.local_document(&super::super::cron_v4::tests::frame(method, p))
                        .await
                        .is_err(),
                    "scope {index} admitted {method}"
                );
            }
        }
        r.sessions
            .entries
            .lock()
            .await
            .insert(name.into(), original);
        assert_eq!(
            read(&r, GET, json!({"sessionKey":"main","path":"USER.md"})).await,
            reference
        );
    }

    #[test]
    fn authored_preview_only_accepts_balanced_resource_free_markup() {
        let wrap = |text: &str| format!("{HEAD}{text}{FOOT}");
        assert!(admitted_html(&wrap("hello <p>Café &amp; tea</p>")));
        assert!(admitted_html(&wrap(
            &("<div>".repeat(32) + &"</div>".repeat(32))
        )));
        assert!(admitted_html(&wrap(&"<br>".repeat(4096))));
        for body in [
            "<div>".repeat(33) + &"</div>".repeat(33),
            "<br>".repeat(4097),
            "x".repeat(MAX_BYTES),
            "<b>unknown</b>".into(),
            "<div id=\"section\"></div>".into(),
            "<div><p>x</div></p>".into(),
            "<p>".into(),
            "</p>".into(),
            "text <".into(),
            "x\u{1}".into(),
            "<img src=\"local.png\">".into(),
            "<script></script>".into(),
            HEAD.into(),
            FOOT.into(),
        ] {
            assert!(!admitted_html(&wrap(&body)));
        }
        assert!(!admitted_html(
            "<!doctype html><html><body>no policy</body></html>"
        ));
    }

    #[tokio::test]
    async fn preview_is_bound_to_an_exact_live_local_document_without_grant() {
        use super::super::cron_v4::tests::frame;
        let r = seeded().await;
        let html = format!("{HEAD}<h1>Café</h1><p>2 &lt; 3</p>{FOOT}");
        read(
            &r,
            "agents.files.set",
            json!({"agentId":"main","name":"USER.md","content":html}),
        )
        .await;
        let query = json!({"sessionKey":"main","path":"USER.md","html":html,"allowScripts":false});
        let ready = r
            .local_document(&frame(PREVIEW, query.clone()))
            .await
            .unwrap();
        assert_eq!(ready, json!({"status":"ready","html":html,"omitted":0}));
        assert!(matches!(
            request(&r, PREVIEW, query.clone()).await,
            RpcDispatchOutcome::Error { .. }
        ));
        for (key, value) in [
            ("allowScripts", json!("no")),
            ("sessionKey", json!("remote")),
            ("path", json!("other.md")),
            ("path", json!("AGENTS.md")),
            ("html", json!("old")),
            ("html", json!("x".repeat(MAX_BYTES + 1))),
            ("messageEntryId", json!("unknown")),
            ("agentId", json!("other")),
        ] {
            let mut p = query.clone();
            p[key] = value;
            assert!(r.local_document(&frame(PREVIEW, p)).await.is_err());
        }
        let unsupported = "<p>no policy</p>";
        read(
            &r,
            "agents.files.set",
            json!({"agentId":"main","name":"USER.md","content":unsupported}),
        )
        .await;
        assert!(r
            .local_document(&frame(PREVIEW, query.clone()))
            .await
            .is_err());
        let p =
            json!({"sessionKey":"main","path":"USER.md","html":unsupported,"allowScripts":true});
        let rejected = r.local_document(&frame(PREVIEW, p.clone())).await.unwrap();
        assert_eq!(
            rejected,
            json!({"status":"unsupported","html":"","omitted":0})
        );
        println!("document-preview-fixture:{}", json!([ready, rejected]));
        println!("document-preview-inputs:{}", json!([query, p]));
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
