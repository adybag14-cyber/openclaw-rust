//! Registered local webchat catalogue. Thread locators include the current
//! session generation and never expose a host, device path or terminal.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const PROVIDER: &str = "rust-local";
const HOST: &str = "gateway";
type Checked<T> = Result<T, RpcDispatchOutcome>;
fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("invalid or unsupported local session catalog request")
}
fn stale() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("session catalog changed or cursor is invalid; list again")
}
fn missing() -> RpcDispatchOutcome {
    RpcDispatchOutcome::not_found("local catalog thread not found")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    catalog_id: Option<String>,
    #[serde(default)]
    metadata_only: bool,
    agent_id: Option<String>,
    host_ids: Option<Vec<String>>,
    search: Option<String>,
    limit_per_host: Option<usize>,
    cursors: Option<BTreeMap<String, String>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Thread {
    catalog_id: String,
    host_id: String,
    thread_id: String,
    agent_id: Option<String>,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Archive {
    catalog_id: String,
    host_id: String,
    thread_id: String,
    agent_id: Option<String>,
    confirm_no_other_runner: bool,
}

fn agent(input: Option<&str>) -> Checked<String> {
    let agent = chat_reads::selected_agent(None, input).map_err(|_| invalid())?;
    is_valid_agent_id(&agent)
        .then_some(agent)
        .ok_or_else(invalid)
}
fn local(e: &SessionEntry, a: &str) -> bool {
    session_ops::local_key(&e.key, a)
        && !e.session_id.is_empty()
        && e.agent_id
            .as_ref()
            .is_none_or(|v| v.eq_ignore_ascii_case(a))
}
fn digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string()))
}
fn thread(e: &SessionEntry) -> String {
    digest(&json!(["rust.local.thread.v1", e.key, e.session_id]))[..32].to_string()
}
fn label(e: &SessionEntry) -> Option<&str> {
    e.presentation_name.as_deref().or(e.label.as_deref())
}
fn summary(e: &SessionEntry, id: &str, writer: bool) -> Value {
    let mut row = json!({"threadId":id,"status":"available","updatedAt":e.updated_at_ms,"recencyAt":e.updated_at_ms,
        "source":PROVIDER,"archived":e.sidebar.archived(),"sessionKey":e.key,"canContinue":writer,"canArchive":writer && session_batch::can_archive(e) && !e.sidebar.archived(),"canOpenTerminal":false});
    if let Some(name) = label(e) {
        row["name"] = json!(name);
    }
    if let Some(group) = &e.category {
        row["customGroup"] = json!(group);
    }
    row
}
fn route(p: &Value, writer: bool) -> Checked<Value> {
    if p.as_object().is_none_or(|m| m.len() != 1) {
        return Err(invalid());
    }
    let selected = if let Some(route) = p.get("routeSegment") {
        let s = route.as_str().ok_or_else(invalid)?;
        if !s.starts_with(|c: char| c.is_ascii_lowercase())
            || !s
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(invalid());
        }
        s
    } else {
        p["catalogId"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(invalid)?
    };
    if selected != PROVIDER {
        return Ok(Value::Null);
    }
    let mut methods = json!({"list":"sessions.catalog.list","read":"sessions.catalog.read","resolve":"sessions.catalog.resolve"});
    if writer {
        methods["continue"] = json!("sessions.catalog.continue");
    }
    Ok(json!({"catalogId":PROVIDER,"routeSegment":PROVIDER,"methods":methods}))
}
fn catalog(hosts: Vec<Value>, writer: bool) -> Value {
    json!({"catalogs":[{"id":PROVIDER,"label":"Local conversations",
        "capabilities":{"continueSession":writer,"archive":writer,"openTerminal":false,"startTerminal":false},
        "shareRoute":{"kind":"thread-id-prefix","routeSegment":PROVIDER,"hostId":HOST,"identifierAlphabet":"lowercase-hex",
            "fullLength":32,"minPrefixLength":12,"lookup":"catalog-list-search-by-thread-id-prefix",
            "ambiguity":"multiple-results-or-next-cursor"},
        "hosts":hosts}]})
}

fn cursor(scope: &str, revision: &str, skip: usize) -> String {
    format!("v1.{skip}.{}", digest(&json!([scope, revision, skip])))
}
fn offset(raw: Option<&str>, scope: &str, revision: &str, total: usize) -> Checked<usize> {
    let Some(raw) = raw else {
        return Ok(0);
    };
    let skip = raw
        .split('.')
        .nth(1)
        .and_then(|x| x.parse::<usize>().ok())
        .ok_or_else(stale)?;
    if skip == 0 || skip >= total || raw != cursor(scope, revision, skip) {
        return Err(stale());
    }
    Ok(skip)
}
fn is_hex(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn valid_limit(max: Option<usize>, default: usize, cap: usize) -> Checked<usize> {
    match max {
        Some(0) => Err(invalid()),
        Some(n) => Ok(n.min(cap)),
        None => Ok(default),
    }
}
fn messages(e: &SessionEntry) -> Vec<Value> {
    let rows = e
        .history
        .iter()
        .filter(|h| {
            h.kind == SessionHistoryKind::Send
                && h.source.as_deref().is_some_and(|s| {
                    matches!(
                        s,
                        "chat"
                            | "chat.send"
                            | "chat.local"
                            | "chat.inject"
                            | "sessions.send"
                            | "agent.user"
                            | "agent.assistant"
                            | "agent.assistant.local"
                    )
                })
                && h.text.as_ref().is_some_and(|s| !s.trim().is_empty())
        })
        .cloned();
    chat_reads::projected_messages(rows, 12000)
        .into_iter()
        .map(|msg| {
            let role = if msg["role"] == "assistant" {
                "agentMessage"
            } else {
                "userMessage"
            };
            json!({"id":msg["id"],"type":role,"text":msg["content"]})
        })
        .collect()
}
fn transcript(e: &SessionEntry, q: &Thread) -> Checked<Value> {
    let items = messages(e);
    let revision = digest(&json!([q.thread_id, items]));
    let total = items.len();
    let limit = valid_limit(q.limit, 40, 100)?;
    let skip = offset(q.cursor.as_deref(), "read", &revision, total)?;
    let end = total - skip;
    let mut start = end;
    let mut budget: usize = 448 * 1024;
    while start > 0 && end - start < limit {
        let Some(remaining) = budget.checked_sub(items[start - 1].to_string().len() + 1) else {
            break;
        };
        budget = remaining;
        start -= 1;
    }
    if start == end && total != 0 {
        return Err(RpcDispatchOutcome::internal_error("catalog item too large"));
    }
    let mut result = json!({"hostId":HOST,"threadId":q.thread_id,"items":&items[start..end]});
    if let Some(name) = label(e) {
        result["label"] = json!(name);
    }
    if start > 0 {
        result["nextCursor"] = json!(cursor("read", &revision, total - start));
    }
    Ok(result)
}
impl RpcDispatcher {
    async fn local_catalog_list(&self, req: &RpcRequestFrame, writer: bool) -> Checked<Value> {
        let input: List = self.session_params(req).await?;
        if input.catalog_id.as_deref().is_some_and(|id| id != PROVIDER)
            || input
                .host_ids
                .as_ref()
                .is_some_and(|ids| ids.len() != 1 || ids[0] != HOST)
            || input.search.as_ref().is_some_and(|s| s.len() > 512)
            || input
                .cursors
                .as_ref()
                .is_some_and(|c| input.catalog_id.is_none() || c.keys().any(|host| host != HOST))
        {
            return Err(invalid());
        }
        let agent = agent(input.agent_id.as_deref())?;
        let limit = valid_limit(input.limit_per_host, 50, 200)?;
        if input.metadata_only {
            return Ok(catalog(vec![], writer));
        }
        let filter = input
            .search
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let prefix = (12..=32).contains(&filter.len()) && is_hex(&filter);
        let mut rows = {
            let entries = self.sessions.entries.lock().await;
            entries
                .values()
                .filter(|e| local(e, &agent))
                .filter_map(|e| {
                    let id = thread(e);
                    let found = filter.is_empty()
                        || id.starts_with(&filter)
                        || (!prefix
                            && (e.key.to_lowercase().contains(&filter)
                                || label(e).is_some_and(|s| s.to_lowercase().contains(&filter))));
                    found.then(|| summary(e, &id, writer))
                })
                .collect::<Vec<_>>()
        };
        rows.sort_by(|a, b| {
            b["updatedAt"]
                .as_u64()
                .cmp(&a["updatedAt"].as_u64())
                .then_with(|| a["threadId"].as_str().cmp(&b["threadId"].as_str()))
        });
        let revision = digest(&json!([agent, filter, writer, rows]));
        let skip = offset(
            input
                .cursors
                .as_ref()
                .and_then(|c| c.get(HOST))
                .map(String::as_str),
            "list",
            &revision,
            rows.len(),
        )?;
        let end = (skip + limit).min(rows.len());
        let mut host = json!({"hostId":HOST,"label":"Rust gateway","kind":"gateway","connected":true,"canStartTerminal":false,"sessions":&rows[skip..end]});
        if end < rows.len() {
            host["nextCursor"] = json!(cursor("list", &revision, end));
        }
        Ok(catalog(vec![host], writer))
    }
    // The thread digest is tied to one generation. Resolve it under the same
    // lock as the write: a reset, key reuse or collision cannot retarget an edit.
    async fn change_catalog_visibility(
        &self,
        agent_id: &str,
        thread_id: &str,
        archive: bool,
    ) -> Checked<Value> {
        let agent_runs = self.agent_runs.state.lock().await;
        let chat = self.chat.state.lock().await;
        let runtime = self.sessions.runtime.lock().await;
        let mut entries = self.sessions.entries.lock().await;
        let mut matching = entries
            .values()
            .filter(|row| local(row, agent_id) && thread(row) == thread_id);
        let entry = matching.next().ok_or_else(missing)?;
        if matching.next().is_some() {
            return Err(stale());
        }
        let result = if archive {
            json!({"ok":true})
        } else {
            json!({"sessionKey":entry.key})
        };
        if archive && !session_batch::can_archive(entry) {
            return Err(invalid());
        }
        if entry.sidebar.archived() == archive {
            return Ok(result);
        }
        if agent_runs
            .entries
            .values()
            .any(|run| run.status == "in_flight")
            || chat
                .runs_by_id
                .values()
                .any(|run| run.session_key == entry.key && run.status == ChatRunStatus::InFlight)
        {
            return Err(RpcDispatchOutcome::bad_request(
                "wait for the active conversation to finish",
            ));
        }
        let mut row = entry.clone();
        row.sidebar.archive(archive, now_ms());
        local_chat::install(&runtime, &mut entries, row)
            .map_err(RpcDispatchOutcome::internal_error)?;
        self.sessions.events.changed("patch", None);
        Ok(result)
    }

    async fn local_catalog(&self, req: &RpcRequestFrame, writer: bool) -> Checked<Value> {
        let method = normalize(&req.method);
        match method.as_str() {
            "sessions.catalog.route" => return route(&req.params, writer),
            "sessions.catalog.list" => return self.local_catalog_list(req, writer).await,
            "sessions.catalog.read" | "sessions.catalog.resolve" => {}
            "sessions.catalog.archive" if writer => {
                let input: Archive = self.session_params(req).await?;
                if input.catalog_id != PROVIDER
                    || input.host_id != HOST
                    || input.thread_id.len() != 32
                    || !is_hex(&input.thread_id)
                    || !input.confirm_no_other_runner
                {
                    return Err(invalid());
                }
                return self
                    .change_catalog_visibility(
                        &agent(input.agent_id.as_deref())?,
                        &input.thread_id,
                        true,
                    )
                    .await;
            }
            "sessions.catalog.continue" if writer => {}
            _ => return Err(invalid()),
        }
        let q: Thread = self.session_params(req).await?;
        if q.catalog_id != PROVIDER
            || q.host_id != HOST
            || q.thread_id.len() != 32
            || !is_hex(&q.thread_id)
            || (method != "sessions.catalog.read" && (q.limit.is_some() || q.cursor.is_some()))
        {
            return Err(invalid());
        }
        let agent = agent(q.agent_id.as_deref())?;
        if method == "sessions.catalog.continue" {
            return self
                .change_catalog_visibility(&agent, &q.thread_id, false)
                .await;
        }
        let entries = self.sessions.entries.lock().await;
        let mut found = entries
            .values()
            .filter(|e| local(e, &agent) && thread(e) == q.thread_id);
        let Some(e) = found.next() else {
            return if method == "sessions.catalog.resolve" {
                Ok(Value::Null)
            } else {
                Err(missing())
            };
        };
        if found.next().is_some() {
            return Err(stale());
        }
        match method.as_str() {
            "sessions.catalog.resolve" => Ok(json!({"sessionKey":e.key,"sessionId":e.session_id})),
            _ => transcript(e, &q),
        }
    }
    pub(crate) async fn handle_local_catalog(
        &self,
        req: &RpcRequestFrame,
        writer: bool,
    ) -> RpcDispatchOutcome {
        match self.local_catalog(req, writer).await {
            Ok(value) => RpcDispatchOutcome::Handled(value),
            Err(e) => e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request, send};
    use super::super::cron_v4::tests::frame;
    use super::*;

    const ARCHIVE: &str = "sessions.catalog.archive";

    async fn sidebar(rpc: &RpcDispatcher, filter: Value) -> Value {
        match rpc
            .list_v4(&frame(
                "sessions.list",
                json!({"rowMode":"sidebar","archived":filter}),
            ))
            .await
        {
            RpcDispatchOutcome::Handled(v) => v,
            other => panic!("unexpected {other:?}"),
        }
    }
    async fn locator(rpc: &RpcDispatcher, key: &str) -> Value {
        let items = read(rpc, LIST, json!({})).await;
        let row = items["catalogs"][0]["hosts"][0]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["sessionKey"] == key)
            .unwrap();
        json!({"catalogId":PROVIDER,"hostId":HOST,"threadId":row["threadId"]})
    }
    #[tokio::test]
    async fn durable_archive_restores_only_the_selected_generation_and_preserves_history() {
        let dir =
            std::env::temp_dir().join(format!("catalog-store-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir(&dir).unwrap();
        let config = json!({"session":{"storePath":dir.join("sessions.json")}});
        let r = RpcDispatcher::new();
        super::super::tests::patch_config(&r, config.clone()).await;
        let key = "agent:main:session:trip";
        let saved = read(
            &r,
            "sessions.create",
            json!({"key":key,"displayName":"Trip"}),
        )
        .await;
        send(&r, key, "a", "private local transcript", "chat.send").await;
        let id = locator(&r, key).await;
        let mut request = id.clone();
        request["confirmNoOtherRunner"] = json!(true);
        let before = read(&r, READ, id.clone()).await;
        let private = read(&r, LIST, json!({})).await;
        assert_eq!(
            private["catalogs"][0]["hosts"][0]["sessions"][0]["canArchive"],
            true
        );
        let initial = sidebar(&r, json!(false)).await;
        let archived = read(&r, ARCHIVE, request.clone()).await;
        assert_eq!(archived, json!({"ok":true}));
        assert_eq!(sidebar(&r, json!(false)).await["count"], 0);
        let page = sidebar(&r, json!(true)).await;
        assert_eq!(page["count"], 1);
        assert_eq!(page["sessions"][0]["archiveReason"], "manual");
        assert_ne!(initial["rowsRevision"], page["rowsRevision"]);
        assert_eq!(
            page["sessions"],
            sidebar(&r, json!("all")).await["sessions"]
        );
        assert_eq!(read(&r, ARCHIVE, request.clone()).await, archived);
        assert_eq!(
            sidebar(&r, json!(true)).await["rowsRevision"],
            page["rowsRevision"]
        );
        let visible = read(&r, LIST, json!({})).await;
        let details = &visible["catalogs"][0]["hosts"][0]["sessions"][0];
        assert_eq!(details["archived"], true);
        assert_eq!(details["canArchive"], false);
        let fresh = RpcDispatcher::new();
        super::super::tests::patch_config(&fresh, config).await;
        assert_eq!(
            sidebar(&fresh, json!(true)).await["rowsRevision"],
            page["rowsRevision"]
        );
        assert_eq!(read(&fresh, READ, id.clone()).await, before);
        let restored = read(&fresh, CONTINUE, id.clone()).await;
        assert_eq!(restored["sessionKey"], key);
        assert_eq!(sidebar(&fresh, json!(false)).await["count"], 1);
        assert_eq!(read(&fresh, READ, id.clone()).await, before);
        let stale = read(
            &fresh,
            "sessions.patchMany",
            json!({"targets":[{"key":key,"expectedSessionId":"other"}],"patch":{"archived":true}}),
        )
        .await;
        assert_eq!(stale["outcomes"][0]["ok"], false);
        assert_eq!(sidebar(&fresh, json!(true)).await["count"], 0);
        let patch = json!({"key":key,"expectedSessionId":saved["sessionId"],"archived":true});
        assert_eq!(
            read(&fresh, "sessions.patch", patch).await["entry"]["archived"],
            true
        );
        let undo=read(&fresh,"sessions.patchMany",json!({"targets":[{"key":key,"expectedSessionId":saved["sessionId"]}],"patch":{"archived":false}})).await;
        assert_eq!(undo["outcomes"][0]["ok"], true);
        assert_eq!(sidebar(&fresh, json!(false)).await["count"], 1);
        fresh
            .sessions
            .entries
            .lock()
            .await
            .get_mut(key)
            .unwrap()
            .session_id = "different".into();
        deny(&fresh, ARCHIVE, request).await;
        assert_eq!(sidebar(&fresh, json!(true)).await["count"], 0);
        println!(
            "archive-fixture:{}",
            json!([archived, page["sessions"][0], visible, restored])
        );
        std::fs::remove_file(dir.join("sessions.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[tokio::test]
    async fn archive_denies_protected_or_unconfirmed_targets_without_mutating_any_row() {
        let r = RpcDispatcher::new();
        let key = "agent:main:session:ordinary";
        let saved = read(&r, "sessions.create", json!({"key":key})).await;
        let main = read(&r, "sessions.create", json!({"key":"main"})).await;
        let mut protected = locator(&r, "agent:main:main").await;
        protected["confirmNoOtherRunner"] = json!(true);
        deny(&r, ARCHIVE, protected).await;
        let id = locator(&r, key).await;
        deny(&r, ARCHIVE, id.clone()).await;
        for (k, v) in [
            ("confirmNoOtherRunner", json!(false)),
            ("agentId", json!("someone")),
            ("hostId", json!("foreign")),
            ("catalogId", json!("other")),
            ("threadId", json!("aaaaa")),
            ("sourceHomeId", json!("outside")),
            ("cursor", json!("page")),
        ] {
            let mut bad = id.clone();
            bad["confirmNoOtherRunner"] = json!(true);
            bad[k] = v;
            deny(&r, ARCHIVE, bad).await;
        }
        let mut valid = id;
        valid["confirmNoOtherRunner"] = json!(true);
        assert!(r
            .local_catalog(&frame(ARCHIVE, valid), false)
            .await
            .is_err());
        for p in [
            json!({"key":"main","expectedSessionId":main["sessionId"],"archived":true}),
            json!({"key":key,"archived":true}),
            json!({"key":key,"archived":true,"pinned":true,"expectedSessionId":saved["sessionId"]}),
        ] {
            deny(&r, "sessions.patch", p).await;
        }
        assert_eq!(sidebar(&r, json!(true)).await["count"], 0);
        assert_eq!(sidebar(&r, json!(false)).await["count"], 2);
    }
    const LIST: &str = "sessions.catalog.list";
    const READ: &str = "sessions.catalog.read";
    const RESOLVE: &str = "sessions.catalog.resolve";
    const CONTINUE: &str = "sessions.catalog.continue";
    const ROUTE: &str = "sessions.catalog.route";
    async fn deny(r: &RpcDispatcher, m: &str, p: Value) {
        assert!(matches!(
            request(r, m, p).await,
            RpcDispatchOutcome::Error { .. }
        ));
    }
    #[tokio::test]
    async fn local_catalog_resolves_only_the_current_session_and_ordinary_chat_rows() {
        let rpc = RpcDispatcher::new();
        let key = "agent:main:session:demo";
        let result = read(
            &rpc,
            "sessions.create",
            json!({"key":key,"displayName":"Sky map"}),
        )
        .await;
        send(&rpc, key, "a", "question", "chat.send").await;
        send(&rpc, key, "b", "answer 🪐", "agent.assistant").await;
        send(
            &rpc,
            "agent:main:cron:secret",
            "x",
            "private task",
            "chat.send",
        )
        .await;
        send(&rpc, "agent:other:main", "y", "private agent", "chat.send").await;
        send(&rpc, key, "tool", "private receipt", "agent.tool.example").await;
        send(&rpc, key, "out", "private external", "send").await;
        {
            let mut entries = rpc.sessions.entries.lock().await;
            let e = entries.get_mut(key).unwrap();
            e.last_to = Some("private endpoint".into());
            e.auth_profile_override = Some("private key name".into());
        }
        let route = read(&rpc, ROUTE, json!({"catalogId":PROVIDER})).await;
        let no_route = read(&rpc, ROUTE, json!({"routeSegment":"missing"})).await;
        assert!(no_route.is_null());
        assert_eq!(route["methods"]["continue"], CONTINUE);
        let meta = read(&rpc, LIST, json!({"metadataOnly":true})).await;
        assert_eq!(meta["catalogs"][0]["hosts"], json!([]));
        let found = read(&rpc, LIST, json!({})).await;
        let rows = &found["catalogs"][0]["hosts"][0]["sessions"];
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["name"], "Sky map");
        let tid = rows[0]["threadId"].as_str().unwrap();
        let by_id = read(
            &rpc,
            LIST,
            json!({"search":&tid[..12],"catalogId":PROVIDER}),
        )
        .await;
        assert_eq!(found, by_id);
        let locator = json!({"catalogId":PROVIDER,"hostId":HOST,"threadId":tid});
        let mut page = locator.clone();
        page["limit"] = json!(1);
        let last = read(&rpc, READ, page.clone()).await;
        assert_eq!(last["items"][0]["type"], "agentMessage");
        page["cursor"] = last["nextCursor"].clone();
        let previous = read(&rpc, READ, page.clone()).await;
        assert_eq!(previous["items"][0]["type"], "userMessage");
        assert!(previous.get("nextCursor").is_none());
        let mapped = read(&rpc, RESOLVE, locator.clone()).await;
        assert_eq!(mapped["sessionId"], result["sessionId"]);
        let back = read(&rpc, CONTINUE, locator.clone()).await;
        assert_eq!(back["sessionKey"], key);
        let mut other = locator.clone();
        other["agentId"] = json!("other");
        assert!(read(&rpc, RESOLVE, other.clone()).await.is_null());
        deny(&rpc, READ, other).await;
        let visible = json!([found, last, previous, mapped, back]).to_string();
        assert!(!visible.contains("private"));
        send(&rpc, key, "c", "new turn", "chat.send").await;
        deny(&rpc, READ, page).await;
        rpc.sessions
            .entries
            .lock()
            .await
            .get_mut(key)
            .unwrap()
            .session_id = "different-generation".into();
        let absent = read(&rpc, RESOLVE, locator.clone()).await;
        assert!(absent.is_null());
        deny(&rpc, CONTINUE, locator.clone()).await;
        deny(&rpc, READ, locator).await;
        println!(
            "local-catalog-fixture:{}",
            json!([route, no_route, meta, found, by_id, last, previous, mapped, back, absent])
        );
    }

    #[tokio::test]
    async fn read_only_capabilities_and_list_cursor_bind_to_exact_public_rows() {
        let r = RpcDispatcher::new();
        for i in 0..3 {
            read(
                &r,
                "sessions.create",
                json!({"displayName":format!("Map {i}")}),
            )
            .await;
        }
        let first = read(&r, LIST, json!({"limitPerHost":1})).await;
        let host = &first["catalogs"][0]["hosts"][0];
        let mut second =
            json!({"catalogId":PROVIDER,"limitPerHost":1,"cursors":{"gateway":host["nextCursor"]}});
        let page = read(&r, LIST, second.clone()).await;
        assert_ne!(
            page["catalogs"][0]["hosts"][0]["sessions"][0]["threadId"],
            host["sessions"][0]["threadId"]
        );
        let listing = r
            .local_catalog(&frame(LIST, json!({})), false)
            .await
            .unwrap();
        assert_eq!(
            listing["catalogs"][0]["capabilities"]["continueSession"],
            false
        );
        assert_eq!(
            listing["catalogs"][0]["hosts"][0]["sessions"][0]["canContinue"],
            false
        );
        let route = r
            .local_catalog(&frame(ROUTE, json!({"routeSegment":PROVIDER})), false)
            .await
            .unwrap();
        assert!(route["methods"].get("continue").is_none());
        let locator =
            json!({"catalogId":PROVIDER,"hostId":HOST,"threadId":host["sessions"][0]["threadId"]});
        assert!(r
            .local_catalog(&frame(CONTINUE, locator.clone()), false)
            .await
            .is_err());
        read(&r, "sessions.create", json!({})).await;
        deny(&r, LIST, second.clone()).await;
        second["cursors"]["gateway"] = json!("forged");
        deny(&r, LIST, second).await;
        for p in [
            json!({"hostIds":["other"]}),
            json!({"catalogId":"external"}),
            json!({"limitPerHost":0}),
            json!({"cursors":{"gateway":"v1"}}),
            json!({"progressId":"x"}),
            json!({"profileRelation":{}}),
        ] {
            deny(&r, LIST, p).await;
        }
        let mut foreign = locator;
        foreign["sourceHomeId"] = json!("foreign");
        deny(&r, READ, foreign).await;
    }
}
