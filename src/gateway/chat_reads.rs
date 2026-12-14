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

impl Snapshot {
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
        if let Some(cursor) = &p.cursor {
            if p.offset.is_some() || p.message_id.is_some() {
                return Err("cursor cannot be combined with offset or messageId");
            }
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
        let tail = if let Some(id) = &p.message_id {
            self.messages
                .iter()
                .position(|m| m["id"] == *id)
                .ok_or("chat message not found")?
                + 1
        } else {
            self.messages.len()
        };
        let offset = p.offset.unwrap_or(0).min(tail);
        let end = tail - offset;
        let mut start = end;
        let mut size = 2;
        while start > 0 && end - start < limit {
            let added = self.messages[start - 1].to_string().len() + usize::from(end != start);
            if size + added > max_bytes {
                break;
            }
            size += added;
            start -= 1;
        }
        if start == end && end > 0 {
            return Err("message exceeds maxBytes; reduce maxChars or increase maxBytes");
        }
        let mut result = json!({
            "sessionKey":self.key, "sessionId":self.id, "messages":&self.messages[start..end],
            "thinkingLevel":self.thinking,"verboseLevel":self.verbose,"offset":offset
        });
        // The original Rust history contract exposes a self-contained page.
        if start < end {
            result["messages"][0]["parentId"] = Value::Null;
        }
        if end == self.messages.len() {
            result["deltaCursor"] = json!(self.cursor(end));
        }
        Ok(result)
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
        if req.method.eq_ignore_ascii_case("chat.startup") && page["kind"] != "reset" {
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
