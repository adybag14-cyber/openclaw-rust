//! Local operator sessions. This backend does not grant computer access,
//! launch a run, mount a worktree or adopt a supplied workspace/policy.
//! Unsupported authority-bearing inputs are errors, never silent defaults.
use super::chat_reads::{projected_messages, selected_agent};
use super::*;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub(super) struct CreateReceipt {
    token_hash: String,
    request_hash: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    key: Option<String>,
    agent_id: Option<String>,
    idempotency_key: Option<String>,
    category: Option<String>,
    label: Option<String>,
    display_name: Option<String>,
    thinking_level: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Get {
    #[serde(alias = "sessionKey")]
    key: String,
    agent_id: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Describe {
    key: String,
    agent_id: Option<String>,
    #[serde(default)]
    include_derived_titles: bool,
    #[serde(default)]
    include_last_message: bool,
}

fn digest(value: &Value) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(value.to_string()))
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= limit && !text.chars().any(char::is_control)
}

fn validate_key(key: &str, agent: Option<&str>) -> Result<String, RpcDispatchOutcome> {
    if !valid_text(key, 512) {
        return Err(RpcDispatchOutcome::bad_request("invalid session key"));
    }
    let key = canonicalize_session_key(key);
    selected_agent(Some(&key), agent).map_err(RpcDispatchOutcome::bad_request)?;
    Ok(key)
}

pub(super) fn project(entry: &SessionEntry, title: bool, last: bool) -> Value {
    let kind = match entry.kind {
        _ if entry.key == "global" => "global",
        SessionKind::Direct | SessionKind::Main => "direct",
        SessionKind::Group | SessionKind::Channel => "group",
        _ => "unknown",
    };
    let view = entry.to_view(false, false);
    let texts = || {
        entry
            .history
            .iter()
            .filter(|e| e.kind == SessionHistoryKind::Send)
            .filter_map(|e| e.text.as_deref())
            .map(str::trim)
            .filter(|t| !t.is_empty())
    };
    let mut row = json!({
        "key": entry.key, "sessionId":entry.session_id, "kind":kind,
        "updatedAt":entry.updated_at_ms,"hasMessages":texts().next().is_some()
    });
    entry.sidebar.project(&mut row);
    let (activity, interaction) = session_list::times(entry);
    if let Some(at) = activity {
        row["lastActivityAt"] = json!(at);
    }
    if let Some(at) = interaction {
        row["lastInteractionAt"] = json!(at);
    }
    // Explicit allowlist: no delivery endpoints, policy or auth profile state.
    for (name, value) in [
        ("agentId", &entry.agent_id),
        ("category", &entry.category),
        ("label", &entry.label),
        ("displayName", &view.display_name),
        ("model", &entry.model_override),
        ("modelProvider", &entry.provider_override),
        ("thinkingLevel", &entry.thinking_level),
    ] {
        if let Some(value) = value.as_ref().filter(|v| !v.is_empty()) {
            row[name] = json!(value);
        }
    }
    if title {
        if let Some(text) = texts().next() {
            let title = truncate_text(text, 120);
            row["derivedTitle"] = json!(title);
            if row.get("displayName").is_none() {
                row["displayName"] = json!(title);
            }
        }
    }
    if last {
        if let Some(text) = texts().next_back() {
            row["lastMessagePreview"] = json!(truncate_text(text, 240));
        }
    }
    row
}

pub(super) fn local_key(key: &str, agent: &str) -> bool {
    let prefix = format!("agent:{agent}:");
    // A supplied key must be in the ordinary local chat namespace;
    // never create reserved cron, hook, subagent or node sessions.
    key.strip_prefix(&prefix).is_some_and(|rest| {
        rest == "main"
            || ["webchat:dm:", "session:"].iter().any(|prefix| {
                rest.strip_prefix(prefix).is_some_and(|id| {
                    !id.is_empty()
                        && id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                })
            })
    })
}

fn created(row: &SessionEntry) -> RpcDispatchOutcome {
    RpcDispatchOutcome::Handled(json!({
        "ok":true,"key":row.key,"sessionId":row.session_id,
        "entry":project(row,false,false),"runStarted":false
    }))
}

pub(super) fn parse<T: serde::de::DeserializeOwned>(
    req: &RpcRequestFrame,
) -> Result<T, RpcDispatchOutcome> {
    if !req.params.is_object()
        || req
            .params
            .as_object()
            .is_some_and(|o| o.values().any(Value::is_null))
    {
        return Err(RpcDispatchOutcome::bad_request(
            "expected an object without null values",
        ));
    }
    decode_params::<T>(&req.params).map_err(|err| {
        RpcDispatchOutcome::bad_request(format!("invalid {} params: {err}", req.method))
    })
}

impl RpcDispatcher {
    pub(super) async fn session_params<T: serde::de::DeserializeOwned>(
        &self,
        req: &RpcRequestFrame,
    ) -> Result<T, RpcDispatchOutcome> {
        let params = parse(req)?;
        self.sync_session_runtime_from_config()
            .await
            .map_err(|_| RpcDispatchOutcome::internal_error("session runtime unavailable"))?;
        Ok(params)
    }

    pub(super) async fn handle_sessions_create(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match self.session_params::<Create>(req).await {
            Ok(p) => p,
            Err(err) => return err,
        };
        let agent = match selected_agent(p.key.as_deref(), p.agent_id.as_deref()) {
            Ok(agent) if is_valid_agent_id(&agent) => agent,
            _ => return RpcDispatchOutcome::bad_request("invalid agent or key"),
        };
        for (field, value, max) in [
            ("idempotencyKey", &p.idempotency_key, 512),
            ("label", &p.label, 512),
            ("displayName", &p.display_name, 500),
            ("model", &p.model, 256),
        ] {
            if value.as_ref().is_some_and(|s| !valid_text(s, max)) {
                return RpcDispatchOutcome::bad_request(format!("invalid {field}"));
            }
        }
        let key = match p.key {
            Some(raw) => {
                let key = match validate_key(&raw, Some(&agent)) {
                    Ok(key) => key,
                    Err(err) => return err,
                };
                if !local_key(&key, &agent) {
                    return RpcDispatchOutcome::bad_request("unsupported local session key");
                }
                key
            }
            None => {
                let mut random = [0u8; 16];
                if getrandom::getrandom(&mut random).is_err() {
                    return RpcDispatchOutcome::internal_error("cannot allocate session key");
                }
                format!(
                    "agent:{agent}:webchat:dm:{}",
                    BASE64_URL_SAFE_NO_PAD.encode(random)
                )
            }
        };
        let mut entry = SessionEntry::new(&key);
        entry.category = match p.category.as_deref().map(session_groups::name).transpose() {
            Ok(value) => value,
            Err(error) => return error,
        };
        entry.label = p.label.map(|v| v.trim().to_owned());
        entry.presentation_name = p.display_name.map(|v| v.trim().to_owned());
        if let Some(value) = p.thinking_level {
            let Some(level) = normalize_thinking_level(&value) else {
                return RpcDispatchOutcome::bad_request("invalid thinkingLevel");
            };
            entry.thinking_level = Some(level.to_owned());
        }
        if let Some(model) = p.model {
            match parse_patch_model(Some(Some(Value::String(model)))) {
                Ok(PatchValue::Set(m)) => {
                    entry.model_override = Some(m.model_override);
                    entry.provider_override = m.provider_override;
                }
                _ => return RpcDispatchOutcome::bad_request("invalid model"),
            }
        }
        if let Err(err) = self.openai_session_defaults().await.check(
            Some(&entry),
            &PatchValue::Keep,
            &PatchValue::Keep,
        ) {
            return RpcDispatchOutcome::bad_request(err);
        }
        entry.create_receipt = p.idempotency_key.map(|token| CreateReceipt {
            token_hash: digest(&json!([agent, token])),
            request_hash: digest(&req.params),
        });
        self.sessions.create_local(entry).await
    }

    pub(super) async fn handle_sessions_get(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match self.session_params::<Get>(req).await {
            Ok(p) => p,
            Err(err) => return err,
        };
        let key = match validate_key(&p.key, p.agent_id.as_deref()) {
            Ok(k) => k,
            Err(err) => return err,
        };
        let limit = p.limit.unwrap_or(200);
        if !(1..=1000).contains(&limit) {
            return RpcDispatchOutcome::bad_request("invalid limit");
        }
        let entries = self.sessions.entries.lock().await;
        let mut messages = entries.get(&key).map(messages).unwrap_or_default();
        messages.drain(..messages.len().saturating_sub(limit));
        if let Some(first) = messages.first_mut() {
            first["parentId"] = Value::Null;
        }
        RpcDispatchOutcome::Handled(json!({"messages":messages}))
    }

    pub(crate) async fn handle_sessions_describe(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
    ) -> RpcDispatchOutcome {
        let p = match self.session_params::<Describe>(req).await {
            Ok(p) => p,
            Err(err) => return err,
        };
        let key = match validate_key(&p.key, p.agent_id.as_deref()) {
            Ok(k) => k,
            Err(err) => return err,
        };
        let entries = self.sessions.entries.lock().await;
        let session = entries.get(&key).map(|e| {
            let mut session = project(e, p.include_derived_titles, p.include_last_message);
            if let Some(goal) = principal.and_then(|p| e.goals.projection(&p.actor(&e.session_id)))
            {
                session["goal"] = goal;
            }
            session
        });
        RpcDispatchOutcome::Handled(json!({"session":session}))
    }
}

fn messages(entry: &SessionEntry) -> Vec<Value> {
    projected_messages(
        entry
            .history
            .iter()
            .filter(|e| e.kind == SessionHistoryKind::Send)
            .cloned(),
        12_000,
    )
}

impl SessionRegistry {
    async fn create_local(&self, entry: SessionEntry) -> RpcDispatchOutcome {
        let mut runtime = self.runtime.lock().await;
        let mut entries = self.entries.lock().await;
        if let Some(receipt) = &entry.create_receipt {
            if let Some(prior) = entries.values().find(|e| {
                e.create_receipt
                    .as_ref()
                    .is_some_and(|r| r.token_hash == receipt.token_hash)
            }) {
                if prior
                    .create_receipt
                    .as_ref()
                    .is_some_and(|r| r.request_hash == receipt.request_hash)
                {
                    return created(prior);
                }
                return RpcDispatchOutcome::bad_request(
                    "idempotency key already used for a different creation",
                );
            }
        }
        if let Some(prior) = entries.get(&entry.key) {
            if entry.create_receipt.is_some() {
                return RpcDispatchOutcome::bad_request("session already exists");
            }
            // Adoption of an existing key never changes labels or model.
            return created(prior);
        }
        if let Some(label) = &entry.label {
            if entries.values().any(|e| {
                e.label
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(label))
            }) {
                return RpcDispatchOutcome::bad_request("session label already exists");
            }
        }
        let mut groups = runtime.groups.clone();
        if let Some(name) = &entry.category {
            if let Err(error) = groups.register(name.clone()) {
                return error;
            }
        }
        if !session_store_path_is_memory(&runtime.store_path) {
            let rows = entries
                .values()
                .chain(std::iter::once(&entry))
                .cloned()
                .collect::<Vec<_>>();
            if persist_session_store_disk_state(&runtime.store_path, &rows, &groups, &runtime.usage)
                .is_err()
            {
                return RpcDispatchOutcome::internal_error("could not persist new session");
            }
        }
        runtime.groups = groups;
        let result = created(&entry);
        entries.insert(entry.key.clone(), entry);
        result
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Search {
    query: String,
    limit: Option<usize>,
    agent_id: Option<String>,
    session_keys: Option<Vec<String>>,
    scope: Option<SearchScope>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchScope {
    agent_id: Option<String>,
    label: Option<String>,
    active_minutes: Option<u64>,
    exclude_subagents: Option<bool>,
    exclude_cron: Option<bool>,
    include_global: Option<bool>,
    include_unknown: Option<bool>,
}

fn folded(text: &str) -> String {
    text.nfkc().flat_map(char::to_lowercase).collect()
}

// Store a literal, Unicode-safe excerpt. Avoid slicing original text with
// offsets from the folded query: normalization may expand a single scalar.
fn excerpt(text: &str, query: &str) -> Option<(String, u64)> {
    let haystack = folded(text);
    let index = haystack.find(query)?;
    let count = haystack.matches(query).take(100).count() as u64;
    if text.chars().count() <= 240 {
        return Some((text.to_owned(), count));
    }
    let pos = haystack[..index].chars().count();
    let start = pos.saturating_sub(80);
    let source = if haystack.chars().count() == text.chars().count() {
        text
    } else {
        &haystack
    };
    let mut excerpt = source.chars().skip(start).take(240).collect::<String>();
    if start > 0 {
        excerpt.insert(0, '…');
    }
    if source.chars().count() > start + 240 {
        excerpt.push('…');
    }
    Some((excerpt, count))
}

impl RpcDispatcher {
    pub(super) async fn handle_sessions_search(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let p = match self.session_params::<Search>(req).await {
            Ok(p) => p,
            Err(err) => return err,
        };
        let limit = p.limit.unwrap_or(10);
        if !(1..=25).contains(&limit)
            || p.query.trim().is_empty()
            || p.query.chars().count() > 4096
            || (p.scope.is_some() && (p.agent_id.is_some() || p.session_keys.is_some()))
        {
            return RpcDispatchOutcome::bad_request("invalid query, limit or incompatible scope");
        }
        let scope = p.scope.unwrap_or_default();
        let agent = p.agent_id.or(scope.agent_id);
        if agent.as_deref().is_some_and(|a| !is_valid_agent_id(a))
            || scope.active_minutes == Some(0)
            || scope.label.as_ref().is_some_and(|l| !valid_text(l, 512))
        {
            return RpcDispatchOutcome::bad_request("invalid search filter");
        }
        let keys = match p.session_keys {
            None => None,
            Some(values) if (1..=200).contains(&values.len()) => {
                let mut keys = HashSet::new();
                for key in values {
                    match validate_key(&key, agent.as_deref()) {
                        Ok(k) => {
                            keys.insert(k);
                        }
                        Err(err) => return err,
                    }
                }
                Some(keys)
            }
            Some(_) => return RpcDispatchOutcome::bad_request("expected 1..200 sessionKeys"),
        };
        let query = folded(p.query.trim());
        let now = now_ms();
        let entries = self.sessions.entries.lock().await;
        let mut ordered = entries
            .values()
            .filter(|e| {
                keys.as_ref().is_none_or(|keys| keys.contains(&e.key))
                    && agent.as_deref().is_none_or(|wanted| {
                        e.agent_id
                            .as_deref()
                            .unwrap_or(DEFAULT_AGENT_ID)
                            .eq_ignore_ascii_case(wanted)
                    })
                    && scope.label.as_deref().is_none_or(|label| {
                        e.label
                            .as_ref()
                            .is_some_and(|v| v.eq_ignore_ascii_case(label))
                    })
                    && scope.active_minutes.is_none_or(|m| {
                        now.saturating_sub(e.updated_at_ms) <= m.saturating_mul(60_000)
                    })
                    && !(scope.exclude_subagents == Some(true)
                        && (e.spawned_by.is_some() || e.key.contains(":subagent:")))
                    && !(scope.exclude_cron == Some(true)
                        && (e.key.starts_with("cron:") || e.key.contains(":cron:")))
                    && !(scope.include_global == Some(false) && is_global_session(e))
                    && !(scope.include_unknown == Some(false) && e.kind == SessionKind::Other)
            })
            .collect::<Vec<_>>();
        ordered.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.key.cmp(&b.key))
        });
        // Bound work and memory even for a pathological local store. Never
        // report an exhaustive search when the budget or output limit cut it.
        let mut remaining = 8 * 1024 * 1024usize;
        let mut truncated = ordered.len() > 2000;
        let mut hits = Vec::new();
        'sessions: for entry in ordered.into_iter().take(2000) {
            for message in messages(entry).into_iter().rev() {
                let Some(text) = message["content"].as_str() else {
                    continue;
                };
                let Some(next) = remaining.checked_sub(text.len()) else {
                    truncated = true;
                    break 'sessions;
                };
                remaining = next;
                let Some((snippet, score)) = excerpt(text, &query) else {
                    continue;
                };
                let hit = json!({
                    "sessionKey":entry.key,"sessionId":entry.session_id,
                    "messageId":message["id"],"role":message["role"],
                    "timestamp":message["timestamp"],"snippet":snippet,"score":score
                });
                let order = (score, message["timestamp"].as_u64().unwrap_or(0));
                let i = hits.partition_point(|(prior, _)| *prior >= order);
                if i < limit {
                    hits.insert(i, (order, hit));
                } else {
                    truncated = true;
                }
                if hits.len() > limit {
                    truncated = true;
                    hits.pop();
                }
            }
        }
        let results = hits.into_iter().map(|(_, hit)| hit).collect::<Vec<_>>();
        RpcDispatchOutcome::Handled(json!({"results":results,"truncated":truncated}))
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request, send};
    use super::super::tests::patch_config;
    use super::*;

    #[tokio::test]
    async fn create_read_describe_search_use_one_transcript_and_safe_row() {
        let rpc = RpcDispatcher::new();
        let created=read(&rpc,"sessions.create",json!({"agentId":"apollo","displayName":"Lunar","model":"test/example","thinkingLevel":"medium","label":"moon"})).await;
        let key = created["key"].as_str().unwrap();
        assert!(key.starts_with("agent:apollo:webchat:dm:"));
        assert_eq!(created["runStarted"], false);
        send(&rpc, key, "a", "What about 月?", "chat.send").await;
        send(&rpc, key, "a-2", "月 moon 🌙 Moon", "agent.assistant").await;
        send(&rpc, key, "a", "ＮＩＧＨＴ moon", "chat.send").await;
        send(&rpc, "agent:main:main", "z", "private moon", "chat.send").await;
        {
            let mut entries = rpc.sessions.entries.lock().await;
            let entry = entries.get_mut(key).unwrap();
            entry.auth_profile_override = Some("sensitive-profile".into());
            entry.exec_node = Some("sensitive-node".into());
            entry.last_to = Some("sensitive-channel".into());
        }
        let own = read(
            &rpc,
            "sessions.describe",
            json!({"key":key,"includeLastMessage":true,"includeDerivedTitles":true}),
        )
        .await;
        let row = &own["session"];
        assert_eq!(row["displayName"], "Lunar");
        assert_eq!(row["derivedTitle"], "What about 月?");
        assert_eq!(row["lastMessagePreview"], "ＮＩＧＨＴ moon");
        assert!(!row.to_string().contains("sensitive"));
        let recent = read(&rpc, "sessions.get", json!({"sessionKey":key,"limit":2})).await;
        assert_eq!(recent["messages"].as_array().unwrap().len(), 2);
        assert!(recent["messages"][0]["parentId"].is_null());
        assert_eq!(recent["messages"][1]["id"], "a-3");
        let hits = read(
            &rpc,
            "sessions.search",
            json!({"agentId":"apollo","query":"MOON","limit":1}),
        )
        .await;
        assert_eq!(hits["truncated"], true);
        let hit = &hits["results"][0];
        assert_eq!(hit["role"], "assistant");
        assert_eq!(hit["score"], 2);
        assert_eq!(hit["messageId"], "a-2");
        assert_eq!(hit["sessionId"], row["sessionId"]);
        assert!(!hits.to_string().contains("private"));
        let folded = read(
            &rpc,
            "sessions.search",
            json!({"query":"night","scope":{"label":"moon","activeMinutes":20}}),
        )
        .await;
        assert_eq!(folded["results"][0]["messageId"], "a-3");
        let limited = read(
            &rpc,
            "sessions.search",
            json!({"query":"moon","sessionKeys":[key]}),
        )
        .await;
        assert_eq!(limited["results"].as_array().unwrap().len(), 2);
        let unknown = read(&rpc, "sessions.describe", json!({"key":"not-here"})).await;
        assert!(unknown["session"].is_null());
        assert_eq!(
            read(&rpc, "sessions.get", json!({"key":"not-here"})).await["messages"],
            json!([])
        );
        println!("session-fixture:{}", json!([created, row, hits, folded]));
    }

    #[tokio::test]
    async fn unsupported_fields_scope_crossovers_and_conflicting_receipts_are_errors() {
        let rpc = RpcDispatcher::new();
        for (method, params) in [
            ("sessions.create", json!({"execNode":"foreign"})),
            ("sessions.create", json!({"cwd":"."})),
            ("sessions.create", json!({"message":"do not start"})),
            ("sessions.create", json!({"label":" "})),
            (
                "sessions.create",
                json!({"key":"agent:main:subagent:other"}),
            ),
            (
                "sessions.create",
                json!({"key":"agent:main:main","agentId":"bar"}),
            ),
            ("sessions.create", json!({"agentId":"x:y"})),
            ("sessions.create", json!({"key":null})),
            ("sessions.create", json!({"model":"broken/"})),
            ("sessions.get", json!({"key":"main","limit":0})),
            ("sessions.describe", json!({"key":"main","agentId":"other"})),
            ("sessions.search", json!({"query":" ","limit":1})),
            ("sessions.search", json!({"query":"abc","limit":26})),
            (
                "sessions.search",
                json!({"query":"x","scope":{},"sessionKeys":["main"]}),
            ),
            ("sessions.search", json!({"query":"x","sessionKeys":[]})),
            (
                "sessions.search",
                json!({"query":"x","recall":{"visibility":"all"}}),
            ),
        ] {
            assert!(
                matches!(
                    request(&rpc, method, params).await,
                    RpcDispatchOutcome::Error { code: 400, .. }
                ),
                "{method}"
            );
        }
        assert!(rpc.sessions.entries.lock().await.is_empty());
        let a = read(&rpc, "sessions.create", json!({"key":"main","label":"one"})).await;
        let b = read(
            &rpc,
            "sessions.create",
            json!({"key":"main","label":"replacement"}),
        )
        .await;
        assert_eq!(a, b);
        assert!(matches!(
            request(&rpc, "sessions.create", json!({"label":"ONE"})).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
    }

    #[tokio::test]
    async fn creation_is_retry_safe_across_tasks_and_restarts() {
        let root = std::env::temp_dir().join(format!("local-create-{}", next_session_id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("sessions.json");
        let config = json!({"session":{"storePath":path}});
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, config.clone()).await;
        let args = json!({"idempotencyKey":"do-not-store-this-token","displayName":"Retry"});
        let (one, two) = tokio::join!(
            read(&rpc, "sessions.create", args.clone()),
            read(&rpc, "sessions.create", args.clone())
        );
        assert_eq!(one, two);
        assert_eq!(rpc.sessions.entries.lock().await.len(), 1);
        let bytes = std::fs::read_to_string(&path).unwrap();
        assert!(!bytes.contains("do-not-store-this-token"));
        let fresh = RpcDispatcher::new();
        patch_config(&fresh, config).await;
        assert_eq!(one, read(&fresh, "sessions.create", args).await);
        assert!(matches!(
            request(
                &fresh,
                "sessions.create",
                json!({"idempotencyKey":"do-not-store-this-token","displayName":"conflict"})
            )
            .await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        assert_eq!(fresh.sessions.entries.lock().await.len(), 1);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn failed_disk_replacement_keeps_old_store_and_does_not_adopt_new_session() {
        let root = std::env::temp_dir().join(format!("failed-creation-{}", next_session_id()));
        std::fs::create_dir(&root).unwrap();
        let marker = root.join("keep.txt");
        std::fs::write(&marker, "original").unwrap();
        let registry = SessionRegistry::new();
        registry.runtime.lock().await.store_path = root.to_string_lossy().into_owned();
        let result = registry
            .create_local(SessionEntry::new("agent:main:main"))
            .await;
        assert!(matches!(
            result,
            RpcDispatchOutcome::Error { code: 500, .. }
        ));
        assert!(registry.entries.lock().await.is_empty());
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "original");
        std::fs::remove_file(marker).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn unicode_excerpt_does_not_split_multibyte_text() {
        let text = "訪".repeat(500) + "ＮＩＧＨＴ 🌓";
        let (snippet, score) = excerpt(&text, "night").unwrap();
        assert_eq!(score, 1);
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with("ＮＩＧＨＴ 🌓"));
    }
}
