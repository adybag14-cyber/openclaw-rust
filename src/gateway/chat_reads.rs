//! Session-local chat reads. Selection and history are copied under the same
//! lock, then projected without exposing decisions or model credentials.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct History {
    #[serde(alias = "session_key")]
    session_key: String,
    agent_id: Option<String>,
    session_id: Option<String>,
    message_id: Option<String>,
    limit: Option<usize>,
    max_bytes: Option<usize>,
    max_chars: Option<usize>,
    tool_result_max_chars: Option<usize>,
    offset: Option<usize>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Message {
    session_key: String,
    agent_id: Option<String>,
    session_id: Option<String>,
    message_id: String,
    max_chars: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Metadata {
    session_key: Option<String>,
    agent_id: Option<String>,
    include_models: Option<bool>,
    if_revision: Option<String>,
}

pub(super) fn selected_agent(
    session_key: Option<&str>,
    agent_id: Option<&str>,
) -> Result<String, &'static str> {
    if session_key.is_some_and(|s| s.trim().is_empty())
        || agent_id.is_some_and(|s| s.trim().is_empty())
    {
        return Err("empty sessionKey or agentId");
    }
    match session_key {
        None => Ok(agent_id
            .unwrap_or(DEFAULT_AGENT_ID)
            .trim()
            .to_ascii_lowercase()),
        Some(key) => {
            let agent =
                resolve_agent_id_from_session_key_input(key).map_err(|_| "invalid sessionKey")?;
            if agent_id.is_some_and(|requested| !requested.trim().eq_ignore_ascii_case(&agent)) {
                return Err("agentId does not match this session");
            }
            Ok(agent)
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    key: String,
    id: Option<String>,
    thinking: Option<String>,
    verbose: Option<String>,
    messages: Vec<Value>,
}

impl SessionRegistry {
    async fn chat_snapshot(&self, key: &str, max_chars: usize) -> Snapshot {
        let key = canonicalize_session_key(key);
        let mut selected = Snapshot {
            key,
            id: None,
            thinking: None,
            verbose: None,
            messages: Vec::new(),
        };
        let (id, thinking, verbose, events) = {
            let entries = self.entries.lock().await;
            let Some(entry) = entries.get(&selected.key) else {
                return selected;
            };
            (
                entry.session_id.clone(),
                entry.thinking_level.clone(),
                entry.verbose_level.clone(),
                entry
                    .history
                    .iter()
                    .filter(|event| event.kind == SessionHistoryKind::Send)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        };
        selected.id = Some(id);
        selected.thinking = thinking;
        selected.verbose = verbose;
        selected.messages = projected_messages(events, max_chars);
        selected
    }
}

pub(super) fn projected_messages(
    events: impl IntoIterator<Item = SessionHistoryEvent>,
    max_chars: usize,
) -> Vec<Value> {
    let mut messages = Vec::new();
    let mut last_id: Option<String> = None;
    let mut counts = HashMap::new();
    let mut used = HashSet::new();
    for e in events {
        let Some(text) = normalize_optional_text(e.text.or(e.command), 12_000) else {
            continue;
        };
        let assistant = e.source.as_deref().is_some_and(|s| {
            s.eq_ignore_ascii_case("chat.inject") || s.starts_with("agent.assistant")
        });
        let role = if assistant { "assistant" } else { "user" };
        let base = normalize_optional_text(e.request_id, 256).unwrap_or_else(|| {
            let digest = Sha256::digest(text.as_bytes());
            format!(
                "msg-{}-{}",
                e.at_ms,
                BASE64_URL_SAFE_NO_PAD.encode(&digest[..12])
            )
        });
        let occurrence = counts.entry(base.clone()).or_insert(0usize);
        *occurrence += 1;
        let message_id = loop {
            let candidate = if *occurrence == 1 {
                base.clone()
            } else {
                format!("{base}-{}", *occurrence)
            };
            if used.insert(candidate.clone()) {
                break candidate;
            }
            *occurrence += 1;
        };
        let content: String = text.chars().take(max_chars).collect();
        messages.push(json!({
            "id":message_id,"parentId":last_id,"role":role,"timestamp":e.at_ms,"content":content
        }));
        last_id = Some(message_id);
    }
    messages
}

// A page cursor points to an existing message. The client still supplies
// and must be allowed to read the session; no access comes from a cursor.
// Preserve the wire field order for byte-for-byte comparison with upstream.
const PAGE_PREFIX: &str = "history-page:";

#[derive(Clone, Copy, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    Older,
    Newer,
}

#[derive(serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PageCursor {
    session_id: String,
    source: String,
    message_id: String,
    direction: Direction,
}

impl PageCursor {
    fn valid(&self) -> bool {
        let fits = |s: &str, max: usize| !s.is_empty() && s.encode_utf16().count() <= max;
        fits(&self.session_id, 1024) && fits(&self.source, 128) && fits(&self.message_id, 1024)
    }

    fn parse(cursor: &str) -> Result<Self, &'static str> {
        let invalid = "invalid history page cursor";
        let raw = cursor
            .strip_prefix(PAGE_PREFIX)
            .filter(|_| cursor.len() <= 4096)
            .ok_or(invalid)?;
        let bytes = BASE64_URL_SAFE_NO_PAD.decode(raw).map_err(|_| invalid)?;
        let page: Self = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
        if !page.valid() {
            return Err(invalid);
        }
        Ok(page)
    }

    fn encode(self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let raw = serde_json::to_vec(&self).ok()?;
        let value = format!("{PAGE_PREFIX}{}", BASE64_URL_SAFE_NO_PAD.encode(raw));
        (value.len() <= 4096).then_some(value)
    }
}

// Half-open range, with one message that must survive response budgeting.
// On a directional read this is the closest *neighbour*, not the anchor.
struct Window {
    start: usize,
    end: usize,
    keep: usize,
}

impl Window {
    fn around(total: usize, index: usize, limit: usize) -> Self {
        let older = limit - 1 - limit / 2;
        let start = index.saturating_sub(older).min(total.saturating_sub(limit));
        Self {
            start,
            end: (start + limit).min(total),
            keep: index,
        }
    }
    fn beside(total: usize, index: usize, limit: usize, direction: Direction) -> Self {
        match direction {
            Direction::Older => Self {
                start: index.saturating_sub(limit),
                end: index,
                keep: index.saturating_sub(1),
            },
            Direction::Newer => Self {
                start: index + 1,
                end: (index + 1 + limit).min(total),
                keep: index + 1,
            },
        }
    }
    fn bound(
        self,
        messages: &[Value],
        bytes: usize,
    ) -> Result<std::ops::Range<usize>, &'static str> {
        if self.start == self.end {
            return Ok(self.start..self.end);
        }
        let charge = |i: usize| messages[i].to_string().len();
        // parentId of the first returned row is normalized to null, which
        // can be larger than an encoded one-character request ID.
        let parent_cost = |i: usize| messages[i]["parentId"].to_string().len();
        let initial = |i: usize| charge(i) - parent_cost(i) + 4;
        let mut spent = 2 + initial(self.keep);
        if spent > bytes {
            return Err("message exceeds maxBytes; reduce maxChars or increase maxBytes");
        }
        let mut first = self.keep;
        let mut end = first + 1;
        let mut older = true;
        let mut newer = true;
        while older || newer {
            older &= first > self.start;
            if older {
                let next = spent - 4 + parent_cost(first) + 1 + initial(first - 1);
                if next <= bytes {
                    spent = next;
                    first -= 1
                } else {
                    older = false
                }
            }
            newer &= end < self.end;
            if newer {
                let next = spent + 1 + charge(end);
                if next <= bytes {
                    spent = next;
                    end += 1
                } else {
                    newer = false
                }
            }
        }
        Ok(first..end)
    }
}

impl Snapshot {
    fn at_anchor(&self, token: &PageCursor, limit: usize) -> Option<Window> {
        if self.id.as_deref() != Some(token.session_id.as_str()) {
            return None;
        }
        // Bind to the selected local key, session generation and projected
        // prefix. Appends are OK. Eviction, a rewrite, changed projections
        // or a different session require a new window. A read never switches
        // a caller to the session encoded in the cursor.
        let source = token.source.strip_prefix("local:")?;
        let size = source.split(':').nth(1)?.parse::<usize>().ok()?;
        if size > self.messages.len() || source != self.cursor(size) {
            return None;
        }
        let index = self.messages[..size]
            .iter()
            .position(|m| m["id"] == token.message_id.as_str())?;
        Some(Window::beside(
            self.messages.len(),
            index,
            limit,
            token.direction,
        ))
    }

    fn response_window(
        &self,
        p: &History,
        limit: usize,
        max_bytes: usize,
    ) -> Result<Value, &'static str> {
        let total = self.messages.len();
        let numeric = p.cursor.is_none() && p.message_id.is_none();
        let offset = p.offset.unwrap_or(0).min(total);
        let window = if let Some(cursor) = p.cursor.as_deref() {
            let token = PageCursor::parse(cursor)?;
            let Some(s) = self.at_anchor(&token, limit) else {
                return Ok(json!({"messages":[],"windowReset":true}));
            };
            s
        } else if let Some(id) = &p.message_id {
            let index = self
                .messages
                .iter()
                .position(|m| m["id"] == *id)
                .ok_or("chat message not found")?;
            Window::around(total, index, limit)
        } else {
            let end = total - offset;
            Window {
                start: end.saturating_sub(limit),
                end,
                keep: end.saturating_sub(1),
            }
        };
        let selected = window.bound(&self.messages, max_bytes)?;
        let mut result = json!({
            "sessionKey":self.key,"sessionId":self.id,"messages":&self.messages[selected.clone()],
            "thinkingLevel":self.thinking,"verboseLevel":self.verbose
        });
        if numeric {
            result["offset"] = json!(offset);
            result["totalMessages"] = json!(total);
            result["hasMore"] = json!(selected.start > 0);
            if selected.start > 0 {
                result["nextOffset"] = json!(total - selected.start)
            }
        }
        if !selected.is_empty() {
            // Preserve the original Rust self-contained page contract.
            result["messages"][0]["parentId"] = Value::Null;
            if let Some(id) = self.id.as_ref() {
                let source = format!("local:{}", self.cursor(total));
                let encode = |i: usize, direction| {
                    PageCursor {
                        session_id: id.clone(),
                        source: source.clone(),
                        message_id: self.messages[i]["id"].as_str()?.to_owned(),
                        direction,
                    }
                    .encode()
                };
                if selected.start > 0 {
                    if let Some(older) = encode(selected.start, Direction::Older) {
                        result["olderCursor"] = json!(older);
                    }
                }
                if selected.end < total {
                    if let Some(newer) = encode(selected.end - 1, Direction::Newer) {
                        result["newerCursor"] = json!(newer);
                    }
                }
            }
        }
        if numeric && selected.end == total {
            result["deltaCursor"] = json!(self.cursor(total));
        }
        Ok(result)
    }

    fn cursor(&self, end: usize) -> String {
        // A cursor is only a cache validator, never a session authority.
        let digest = Sha256::digest(
            json!([self.key, self.id, &self.messages[..end]])
                .to_string()
                .as_bytes(),
        );
        format!("rs1:{end}:{}", BASE64_URL_SAFE_NO_PAD.encode(digest))
    }

    fn page(&self, p: &History) -> Result<Value, &'static str> {
        let limit = p.limit.unwrap_or(200);
        let max_bytes = p
            .max_bytes
            .unwrap_or(20 * 1024 * 1024)
            .min(20 * 1024 * 1024);
        if !(1..=1_000).contains(&limit)
            || max_bytes < 1024
            || p.max_chars.is_some_and(|n| !(1..=500_000).contains(&n))
            || p.tool_result_max_chars
                .is_some_and(|n| !(1..=500_000).contains(&n))
            || p.message_id
                .as_deref()
                .is_some_and(|id| id.trim().is_empty())
        {
            return Err("invalid chat history bounds");
        }
        if p.offset.is_some() && p.message_id.is_some() {
            return Err("offset and messageId cannot be used together");
        }
        if p.cursor.is_some() && (p.offset.is_some() || p.message_id.is_some()) {
            return Err("cursor cannot be used with offset or messageId");
        }
        if p.session_id.is_some() && p.message_id.is_none() {
            return Err("sessionId requires messageId");
        }
        if let Some(cursor) = p
            .cursor
            .as_ref()
            .filter(|value| !value.starts_with(PAGE_PREFIX))
        {
            let end = self.messages.len();
            let from = cursor
                .split(':')
                .nth(1)
                .and_then(|s| s.parse::<usize>().ok());
            if let Some(start) = from.filter(|n| *n <= end && self.cursor(*n) == *cursor) {
                let delta = &self.messages[start..];
                if delta.len() <= limit && json!(delta).to_string().len() <= max_bytes {
                    return Ok(
                        json!({"kind":"delta","messages":delta,"deltaCursor":self.cursor(end)}),
                    );
                }
            }
            // Never silently skip evicted rows, a changed session or a large delta.
            return Ok(json!({"kind":"reset"}));
        }
        self.response_window(p, limit, max_bytes)
    }
}

impl RpcDispatcher {
    pub(super) async fn handle_chat_history(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match decode_params::<History>(&req.params) {
            Ok(value) => value,
            Err(err) => {
                return RpcDispatchOutcome::bad_request(format!(
                    "invalid {} params: {err}",
                    req.method
                ))
            }
        };
        let agent = match selected_agent(Some(&p.session_key), p.agent_id.as_deref()) {
            Ok(agent) => agent,
            Err(message) => return RpcDispatchOutcome::bad_request(message),
        };
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session runtime unavailable");
        }
        let snapshot = self
            .sessions
            .chat_snapshot(&p.session_key, p.max_chars.unwrap_or(12_000))
            .await;
        if p.session_id
            .as_ref()
            .is_some_and(|requested| Some(requested) != snapshot.id.as_ref())
        {
            return RpcDispatchOutcome::not_found("session not found");
        }
        let mut page = match snapshot.page(&p) {
            Ok(value) => value,
            Err(message) => return RpcDispatchOutcome::bad_request(message),
        };
        if req.method.eq_ignore_ascii_case("chat.startup")
            && page["kind"] != "reset"
            && page["windowReset"] != true
        {
            page["metadata"] = self.chat_metadata(&agent, true, None).await;
        }
        RpcDispatchOutcome::Handled(page)
    }

    pub(super) async fn handle_chat_message_get(
        &self,
        req: &RpcRequestFrame,
    ) -> RpcDispatchOutcome {
        let p = match decode_params::<Message>(&req.params) {
            Ok(value) => value,
            Err(err) => {
                return RpcDispatchOutcome::bad_request(format!(
                    "invalid chat.message.get params: {err}"
                ))
            }
        };
        if p.message_id.trim().is_empty()
            || p.max_chars.is_some_and(|n| !(1..=8_000_000).contains(&n))
            || p.session_id
                .as_deref()
                .is_some_and(|id| id.trim().is_empty())
        {
            return RpcDispatchOutcome::bad_request("invalid message selector or maxChars");
        }
        if let Err(message) = selected_agent(Some(&p.session_key), p.agent_id.as_deref()) {
            return RpcDispatchOutcome::bad_request(message);
        }
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session runtime unavailable");
        }
        let snapshot = self
            .sessions
            .chat_snapshot(&p.session_key, p.max_chars.unwrap_or(12_000))
            .await;
        if p.session_id.is_none() || p.session_id == snapshot.id {
            if let Some(message) = snapshot.messages.iter().find(|m| m["id"] == p.message_id) {
                return RpcDispatchOutcome::Handled(json!({"ok":true,"message":message}));
            }
        }
        RpcDispatchOutcome::Handled(json!({"ok":false,"unavailableReason":"not_found"}))
    }

    async fn chat_metadata(
        &self,
        agent: &str,
        include_models: bool,
        previous: Option<&str>,
    ) -> Value {
        let mut data = json!({"swarmEnabled":false,"commands":[]});
        if include_models {
            let config = self.config.get_snapshot().await;
            let mut entries = self
                .models
                .resolve_catalog_for_listing(Some(&config.config));
            ModelRegistry::sort_models(&mut entries);
            data["models"] = json!(Self::catalog_rows(entries, &config.config, true, true));
        }
        let revision = BASE64_URL_SAFE_NO_PAD
            .encode(Sha256::digest(json!([agent, &data]).to_string().as_bytes()));
        if !include_models && previous == Some(revision.as_str()) {
            return json!({"swarmEnabled":false,"unchanged":true,"revision":revision});
        }
        data["revision"] = json!(revision);
        data
    }

    pub(super) async fn handle_chat_metadata(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match decode_params::<Metadata>(&req.params) {
            Ok(value) => value,
            Err(err) => {
                return RpcDispatchOutcome::bad_request(format!(
                    "invalid chat.metadata params: {err}"
                ))
            }
        };
        if p.if_revision.as_ref().is_some_and(String::is_empty) {
            return RpcDispatchOutcome::bad_request("empty metadata revision");
        }
        let agent = match selected_agent(p.session_key.as_deref(), p.agent_id.as_deref()) {
            Ok(agent) => agent,
            Err(message) => return RpcDispatchOutcome::bad_request(message),
        };
        RpcDispatchOutcome::Handled(
            self.chat_metadata(
                &agent,
                p.include_models.unwrap_or(true),
                p.if_revision.as_deref(),
            )
            .await,
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::gateway) async fn request(
        rpc: &RpcDispatcher,
        name: &str,
        params: Value,
    ) -> RpcDispatchOutcome {
        rpc.handle_request(&RpcRequestFrame {
            id: "read-test".into(),
            method: name.into(),
            params,
        })
        .await
    }
    pub(in crate::gateway) async fn read(rpc: &RpcDispatcher, name: &str, params: Value) -> Value {
        match request(rpc, name, params).await {
            RpcDispatchOutcome::Handled(value) => value,
            RpcDispatchOutcome::Error { message, .. } => panic!("{name} failed: {message}"),
            _ => panic!("unexpected {name}"),
        }
    }
    pub(in crate::gateway) async fn send(
        rpc: &RpcDispatcher,
        key: &str,
        id: &str,
        text: &str,
        source: &str,
    ) {
        rpc.sessions
            .record_send(SessionSend {
                session_key: key.into(),
                request_id: Some(id.into()),
                message: Some(text.into()),
                command: None,
                source: source.into(),
                channel: None,
                to: None,
                account_id: None,
                thread_id: None,
                reply_back: None,
            })
            .await;
    }

    fn fixture_window() -> Snapshot {
        let messages = (0usize..7)
            .map(|index| {
                let id = format!("at-{index}");
                let parent = index.checked_sub(1).map(|n| format!("at-{n}"));
                json!({"id":id,"parentId":parent,"role":"user","content":format!("line {index}")})
            })
            .collect();
        Snapshot {
            key: "agent:main:session:walk".into(),
            id: Some("fixture-local-1".into()),
            thinking: None,
            verbose: None,
            messages,
        }
    }
    fn page_of(snapshot: &Snapshot, params: Value) -> Value {
        let p: History = serde_json::from_value(params).unwrap();
        snapshot.page(&p).unwrap()
    }
    #[test]
    fn anchors_match_reference_window_matrix() {
        let snapshot = fixture_window();
        let source = format!("local:{}", snapshot.cursor(snapshot.messages.len()));
        let mut cases = Vec::new();
        let mut add = |params: Value| {
            let result = page_of(&snapshot, params.clone());
            let visible = result["messages"].as_array().unwrap();
            if !visible.is_empty() {
                assert_eq!(visible[0]["parentId"], Value::Null)
            }
            let ids = visible
                .iter()
                .map(|m| m["id"].as_str().unwrap())
                .collect::<Vec<_>>();
            cases.push(json!([
                params,
                ids,
                result["olderCursor"],
                result["newerCursor"],
                result["hasMore"],
                result["nextOffset"],
                result["totalMessages"]
            ]));
        };
        for limit in [1, 2, 3, 6] {
            for offset in [0, 1, 5, 9] {
                add(json!({"sessionKey":snapshot.key,"offset":offset,"limit":limit}));
            }
            for message in &snapshot.messages {
                let id = message["id"].as_str().unwrap();
                add(
                    json!({"sessionKey":snapshot.key,"messageId":id,"limit":limit,"sessionId":snapshot.id}),
                );
                for direction in [Direction::Older, Direction::Newer] {
                    let cursor = PageCursor {
                        session_id: snapshot.id.clone().unwrap(),
                        source: source.clone(),
                        message_id: id.into(),
                        direction,
                    }
                    .encode()
                    .unwrap();
                    add(json!({"sessionKey":snapshot.key,"cursor":cursor,"limit":limit}));
                }
            }
        }
        assert_eq!(cases.len(), 100);
        let mut failures = Vec::new();
        for args in [
            json!({"cursor":"history-page:?"}),
            json!({"messageId":"at-1","offset":0}),
            json!({"cursor":"x","offset":0}),
            json!({"cursor":"x","messageId":"at-1"}),
            json!({"sessionId":"fixture-local-1"}),
        ] {
            let mut p = args.clone();
            p["sessionKey"] = json!(snapshot.key);
            let expected = snapshot
                .page(&serde_json::from_value(p).unwrap())
                .unwrap_err();
            failures.push(json!([args, expected]));
        }
        println!(
            "HISTORY_WINDOW_FIXTURE={}",
            json!({"source":source,"cases":cases,"failures":failures})
        );
    }
    #[tokio::test]
    async fn directional_pages_survive_appends_not_other_sessions_or_rewrites() {
        let rpc = RpcDispatcher::new();
        rpc.sync_session_runtime_from_config().await.unwrap();
        let key = "agent:main:session:first";
        let other = "agent:main:session:other";
        for id in ["a", "b", "c", "d", "e"] {
            send(&rpc, key, id, id, "chat.send").await;
            send(&rpc, other, id, "other private message", "chat.send").await;
        }
        let params = json!({"sessionKey":key,"limit":2});
        let tail = read(&rpc, "chat.startup", params).await;
        assert_eq!(tail["totalMessages"], 5);
        assert_eq!(tail["nextOffset"], 2);
        assert_eq!(tail["messages"][0]["id"], "d");
        let since = &tail["deltaCursor"];
        let token = &tail["olderCursor"];
        assert!(token.as_str().unwrap().starts_with(PAGE_PREFIX));
        let rejected = json!({"messages":[],"windowReset":true});
        let cross = read(
            &rpc,
            "chat.startup",
            json!({"sessionKey":other,"cursor":token}),
        )
        .await;
        assert_eq!(cross, rejected);
        send(&rpc, key, "f", "next", "chat.send").await;
        let back = read(
            &rpc,
            "chat.history",
            json!({"sessionKey":key,"limit":2,"cursor":token}),
        )
        .await;
        assert_eq!(back["messages"][0]["id"], "b");
        assert_eq!(back["messages"][1]["id"], "c");
        assert!(back.get("deltaCursor").is_none());
        let forward = read(
            &rpc,
            "chat.history",
            json!({"sessionKey":key,"limit":3,"cursor":back["newerCursor"]}),
        )
        .await;
        assert_eq!(forward["messages"][0]["id"], "d");
        assert_eq!(forward["messages"][2]["id"], "f");
        let delta = read(
            &rpc,
            "chat.history",
            json!({"sessionKey":key,"cursor":since}),
        )
        .await;
        assert_eq!(delta["kind"], "delta");
        assert_eq!(delta["messages"][0]["id"], "f");
        let mut changed = rpc.sessions.chat_snapshot(key, 12_000).await;
        let retry = json!({"sessionKey":key,"cursor":token});
        changed.messages[0]["content"] = json!("changed");
        assert_eq!(page_of(&changed, retry.clone()), rejected);
        changed.messages.remove(0);
        assert_eq!(page_of(&changed, retry.clone()), rejected);
        changed.id = Some("replacement".into());
        assert_eq!(page_of(&changed, retry), rejected);
        for bad in [
            json!({"sessionKey":key,"cursor":token,"offset":0}),
            json!({"sessionKey":key,"cursor":token,"messageId":"b"}),
            json!({"sessionKey":key,"cursor":"history-page:!!!"}),
            json!({"sessionKey":key,"cursor":format!("history-page:{}","a".repeat(4097))}),
            json!({"sessionKey":key,"messageId":"b","offset":0}),
            json!({"sessionKey":key,"sessionId":tail["sessionId"]}),
        ] {
            assert!(matches!(
                request(&rpc, "chat.history", bad).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
    }
    #[test]
    fn directional_budget_leaves_no_invisible_hole() {
        let mut snapshot = fixture_window();
        for msg in &mut snapshot.messages {
            msg["content"] = json!("語".repeat(220));
        }
        let key = &snapshot.key;
        let middle = page_of(
            &snapshot,
            json!({"sessionKey":key,"limit":5,"maxBytes":1024,"messageId":"at-3"}),
        );
        assert_eq!(middle["messages"].as_array().unwrap().len(), 1);
        assert_eq!(middle["messages"][0]["id"], "at-3");
        for (field, want) in [("olderCursor", "at-2"), ("newerCursor", "at-4")] {
            let page = page_of(
                &snapshot,
                json!({"sessionKey":key,"cursor":middle[field],"maxBytes":1024}),
            );
            assert_eq!(page["messages"][0]["id"], want);
            assert_eq!(page["messages"].as_array().unwrap().len(), 1);
            assert!(page["messages"].to_string().len() <= 1024);
        }
        snapshot.messages[3]["parentId"] = json!("x");
        let msg = snapshot.messages[3].clone();
        let encoded = json!([msg]).to_string().len();
        let request = Window::around(7, 3, 1);
        assert!(request.bound(&snapshot.messages, encoded).is_err());
        assert_eq!(
            Window::around(7, 3, 1)
                .bound(&snapshot.messages, encoded + 1)
                .unwrap(),
            3..4
        );
    }

    #[tokio::test]
    async fn session_local_startup_message_get_and_deltas() {
        let rpc = RpcDispatcher::new();
        rpc.sync_session_runtime_from_config().await.unwrap();
        let key = "agent:main:main";
        send(&rpc, key, "a", "first", "chat.send").await;
        send(&rpc, key, "b", "🌕second", "agent.assistant").await;
        let page = read(&rpc, "chat.startup", json!({"sessionKey":key,"limit":1})).await;
        assert!(page["metadata"]["models"].is_array());
        assert_eq!(page["messages"][0]["role"], "assistant");
        assert_eq!(page["messages"][0]["parentId"], Value::Null);
        let fetched = read(
            &rpc,
            "chat.message.get",
            json!({
                "sessionKey":key,"sessionId":page["sessionId"],"messageId":"b","maxChars":1
            }),
        )
        .await;
        assert_eq!(fetched["message"]["content"], "🌕");
        let row = read(
            &rpc,
            "chat.history",
            json!({"sessionKey":key,"offset":1,"limit":1}),
        )
        .await;
        assert_eq!(row["messages"][0]["id"], "a");
        assert!(row.get("deltaCursor").is_none());
        let since = page["deltaCursor"].clone();
        let replay = read(
            &rpc,
            "chat.history",
            json!({"sessionKey":key,"cursor":since}),
        )
        .await;
        assert_eq!(replay["kind"], "delta");
        assert_eq!(replay["messages"], json!([]));
        send(&rpc, key, "c", "third", "chat.inject").await;
        let delta = read(
            &rpc,
            "chat.history",
            json!({"sessionKey":key,"cursor":since}),
        )
        .await;
        assert_eq!(delta["messages"][0]["id"], "c");
        assert_ne!(delta["deltaCursor"], since);
        let miss = read(
            &rpc,
            "chat.message.get",
            json!({"sessionKey":key,"sessionId":"other","messageId":"b"}),
        )
        .await;
        assert_eq!(miss, json!({"ok":false,"unavailableReason":"not_found"}));
        let reset = read(
            &rpc,
            "chat.history",
            json!({"sessionKey":"agent:main:other","cursor":since}),
        )
        .await;
        assert_eq!(reset, json!({"kind":"reset"}));
        for invalid in [
            json!({"sessionKey":key,"agentId":"different"}),
            json!({"sessionKey":key,"maxBytes":1}),
            json!({"sessionKey":key,"limit":0}),
            json!({"sessionKey":key,"cursor":since,"offset":0}),
        ] {
            assert!(matches!(
                request(&rpc, "chat.history", invalid).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        println!(
            "chat-fixture:{}",
            json!([fetched, miss, replay, delta, reset])
        );
    }

    #[tokio::test]
    async fn revision_omits_unchanged_commands_without_exposing_profile_data() {
        let rpc = RpcDispatcher::new();
        let args = json!({"agentId":"main","includeModels":false});
        let first = read(&rpc, "chat.metadata", args.clone()).await;
        assert_eq!(first["commands"], json!([]));
        assert!(first.get("models").is_none());
        let mut next = args;
        next["ifRevision"] = first["revision"].clone();
        let unchanged = read(&rpc, "chat.metadata", next).await;
        assert_eq!(unchanged["unchanged"], true);
        assert!(unchanged.get("commands").is_none());
        assert!(matches!(
            request(&rpc, "chat.metadata", json!({"authProfileId":"private"})).await,
            RpcDispatchOutcome::Error { .. }
        ));
    }
}
