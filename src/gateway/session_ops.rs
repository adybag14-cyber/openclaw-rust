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

pub(super) fn public_kind(entry: &SessionEntry) -> &'static str {
    match entry.kind {
        _ if entry.key == "global" => "global",
        SessionKind::Direct | SessionKind::Main => "direct",
        SessionKind::Group | SessionKind::Channel => "group",
        _ => "unknown",
    }
}

pub(super) fn project(entry: &SessionEntry, title: bool, last: bool) -> Value {
    let kind = public_kind(entry);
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

pub(super) fn available_local(row: &SessionEntry, key: &str) -> bool {
    let descriptor = parse_session_key(key);
    row.key == key
        && !row.session_id.trim().is_empty()
        && session_ops::local_key(key, DEFAULT_AGENT_ID)
        && row.kind == descriptor.kind
        && row.channel == descriptor.channel
        && row.agent_id.as_deref() == Some(DEFAULT_AGENT_ID)
        && row.spawned_by.is_none()
        && row.spawn_depth.is_none_or(|n| n == 0)
        && !row.sidebar.snoozed(now_ms())
        && !row.sidebar.archived()
        && row.exec_node.is_none()
        && row.exec_host.is_none()
        && row.last_to.is_none()
        && row.last_account_id.is_none()
        && row.last_thread_id.is_none()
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
        self.describe_for_viewer(req, principal, None).await
    }

    pub(crate) async fn describe_for_viewer(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        viewer: Option<&involvement::Viewer>,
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
            involvement::present(e, viewer, &mut session);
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
            if persist_session_store_disk_state(
                &runtime.store_path,
                &rows,
                &groups,
                &runtime.usage,
                &runtime.installed,
            )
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
    scope: Option<Value>,
}

fn folded(text: &str) -> String {
    text.nfkc().flat_map(char::to_lowercase).collect()
}

// Match JavaScript's trim/split policy. The length limit is UTF-16 units,
// not the number of bytes, scalar values, or normalized output characters.
fn search_space(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{0085}' && c.is_whitespace())
}

fn query_terms(input: &str) -> Option<Vec<String>> {
    let query = input.trim_matches(search_space);
    if query.is_empty() || query.encode_utf16().count() > 4096 {
        return None;
    }
    let mut seen = HashSet::new();
    let terms = query
        .split(search_space)
        .filter(|part| !part.is_empty())
        .map(folded)
        .filter(|term| !term.is_empty() && seen.insert(term.clone()))
        .collect::<Vec<_>>();
    (!terms.is_empty()).then_some(terms)
}

// Case/compatibility folding may expand or combine the source. Count the
// decomposed prefix to recover a focus on original display text. A partial
// hit inside one ligature highlights that entire source character.
fn focus_units(text: &str, haystack: &str, at: usize, through: usize) -> Option<(usize, usize)> {
    if text.is_ascii() {
        return Some((at, through));
    }
    let first = haystack[..at].nfkd().count();
    let last = first + haystack[at..through].nfkd().count();
    let mut count = 0;
    let mut units = 0;
    let mut from = None;
    for c in text.chars() {
        count += if c.is_ascii() {
            1
        } else {
            std::iter::once(c)
                .nfkd()
                .flat_map(char::to_lowercase)
                .count()
        };
        if from.is_none() && count > first {
            from = Some(units);
        }
        units += c.len_utf16();
        if count >= last {
            return Some((from?, units));
        }
    }
    None
}

fn byte_boundary(text: &str, units: usize, round_up: bool) -> usize {
    let mut offset = 0;
    for (index, c) in text.char_indices() {
        if offset == units {
            return index;
        }
        offset += c.len_utf16();
        if offset > units {
            return if round_up {
                index + c.len_utf8()
            } else {
                index
            };
        }
    }
    text.len()
}

fn bounded_snippet(text: &str, focus: Option<(usize, usize)>) -> (String, usize, &str) {
    const MAX: usize = 500;
    let (from, until) = focus.unwrap_or_default();
    let mut prefix = if until.saturating_sub(from) <= MAX - 2 {
        "… "
    } else {
        ""
    };
    let start = if until > MAX {
        from.min(
            from.saturating_sub(160)
                .max(until.saturating_sub(MAX - prefix.encode_utf16().count())),
        )
    } else {
        0
    };
    if start == 0 {
        prefix = "";
    }
    let from_byte = byte_boundary(text, start, true);
    let source = &text[from_byte..];
    let visible = byte_boundary(source, MAX - prefix.encode_utf16().count(), false);
    let suffix = if visible < source.len() { "…" } else { "" };
    (
        format!("{prefix}{}{suffix}", &source[..visible]),
        from_byte,
        &source[..visible],
    )
}

// The in-memory matcher uses literal NFKC substrings, not a SQL query.
// All distinct whitespace terms must be present in this same message.
// The line numbering is over the local projected message (as in sessions.get),
// not storage metadata. Never infer a line from a clipped-out hit, and don't
// let an ellipsis manufacture a match. Only complete terms inside the visible
// window are annotated. This does not claim FTS token ranking or indexed lines.
struct SearchExcerpt {
    snippet: String,
    score: u64,
    match_lines: Vec<usize>,
}

fn matched_excerpt(text: &str, terms: &[String], include_lines: bool) -> Option<SearchExcerpt> {
    let haystack = folded(text);
    let mut best = None;
    let mut score = 0;
    for term in terms {
        let at = haystack.find(term)?;
        let focus = (at, at + term.len());
        if best.is_none_or(|prior| focus < prior) {
            best = Some(focus);
        }
        score = (score + haystack.matches(term).take(100).count() as u64).min(100);
    }
    let (at, through) = best?;
    let (snippet, from, visible) = bounded_snippet(text, focus_units(text, &haystack, at, through));
    let match_lines = if include_lines {
        let before = text.as_bytes()[..from]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        let window = folded(visible);
        window
            .split('\n')
            .enumerate()
            .filter_map(|(index, line)| {
                (!line.is_empty() && terms.iter().any(|term| line.contains(term.as_str())))
                    .then_some(index + before)
            })
            .take(48)
            .collect()
    } else {
        Vec::new()
    };
    Some(SearchExcerpt {
        snippet,
        score,
        match_lines,
    })
}

#[cfg(test)]
fn excerpt(text: &str, terms: &[String]) -> Option<(String, u64)> {
    let hit = matched_excerpt(text, terms, false)?;
    Some((hit.snippet, hit.score))
}

impl RpcDispatcher {
    pub(super) async fn handle_sessions_search(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        self.search_with_pins(req, &session_pins::View::Legacy)
            .await
    }

    pub(crate) async fn search_with_pins(
        &self,
        req: &RpcRequestFrame,
        pins: &session_pins::View,
    ) -> RpcDispatchOutcome {
        self.search_page(req, pins, false).await
    }

    pub(crate) async fn search_page(
        &self,
        req: &RpcRequestFrame,
        pins: &session_pins::View,
        include_lines: bool,
    ) -> RpcDispatchOutcome {
        self.search_for_viewer(req, pins, include_lines, None).await
    }

    pub(crate) async fn search_for_viewer(
        &self,
        req: &RpcRequestFrame,
        pins: &session_pins::View,
        include_lines: bool,
        viewer: Option<&involvement::Viewer>,
    ) -> RpcDispatchOutcome {
        let p = match self.session_params::<Search>(req).await {
            Ok(p) => p,
            Err(err) => return err,
        };
        let limit = p.limit.unwrap_or(10);
        if !(1..=25).contains(&limit)
            || p.query.encode_utf16().count() > 4096
            || (p.scope.is_some() && (p.agent_id.is_some() || p.session_keys.is_some()))
        {
            return RpcDispatchOutcome::bad_request("invalid query, limit or incompatible scope");
        }
        let Some(terms) = query_terms(&p.query) else {
            return RpcDispatchOutcome::bad_request("invalid search query");
        };
        let scope = match p
            .scope
            .as_ref()
            .map(|value| session_list::SearchRoster::parse(value, pins))
            .transpose()
        {
            Ok(scope) => scope,
            Err(err) => return err,
        };
        let agent = p.agent_id;
        if agent.as_deref().is_some_and(|a| !is_valid_agent_id(a)) {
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
                    && scope
                        .as_ref()
                        .is_none_or(|filter| filter.includes(e, pins, now))
            })
            .collect::<Vec<_>>();
        ordered.sort_by_cached_key(|entry| {
            let rank = scope
                .as_ref()
                .map(|filter| filter.order(entry, pins, now))
                .unwrap_or((0, entry.updated_at_ms));
            (std::cmp::Reverse(rank), entry.key.as_str())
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
                let Some(next) = remaining.checked_sub(text.len().saturating_mul(terms.len()))
                else {
                    truncated = true;
                    break 'sessions;
                };
                remaining = next;
                let Some(SearchExcerpt {
                    snippet,
                    score,
                    match_lines,
                }) = matched_excerpt(text, &terms, include_lines && scope.is_some())
                else {
                    continue;
                };
                let mut hit = json!({
                    "sessionKey":entry.key,"sessionId":entry.session_id,
                    "messageId":message["id"],"role":message["role"],
                    "timestamp":message["timestamp"],"snippet":snippet,"score":score
                });
                if !match_lines.is_empty() {
                    hit["matchLines"] = json!(match_lines);
                }
                let order = (
                    score,
                    message["timestamp"].as_u64().unwrap_or(0),
                    std::cmp::Reverse(entry.key.as_str()),
                    std::cmp::Reverse(message["id"].as_str().unwrap_or_default().to_string()),
                );
                let i = hits.partition_point(|(prior, _)| prior >= &order);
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
        let mut response = json!({"truncated":truncated});
        if scope.is_some() {
            // Use the same locked incarnation and the same negotiated pins.
            // Never return an inventory of excluded, unmatched or cut rows.
            let mut seen = HashSet::new();
            response["sessions"] = Value::Array(
                results
                    .iter()
                    .filter_map(|hit| {
                        let key = hit["sessionKey"].as_str()?;
                        let entry = entries.get(key)?;
                        if hit["sessionId"] != entry.session_id || !seen.insert(key) {
                            return None;
                        }
                        let mut row = project(entry, false, false);
                        involvement::present(entry, viewer, &mut row);
                        pins.present(pins.rank(entry, now), &mut row);
                        Some(row)
                    })
                    .collect(),
            );
        }
        response["results"] = Value::Array(results);
        RpcDispatchOutcome::Handled(response)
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
    fn stale_personal_pin_reads_discard_the_whole_page() {
        let personal = |keys: &[&str]| {
            session_pins::View::personal(
                &keys
                    .iter()
                    .map(|key| json!(format!("session:agent:main:session:{key}")))
                    .collect::<Vec<_>>(),
            )
        };
        let first = personal(&["a", "b"]);
        let sensitive = || {
            RpcDispatchOutcome::Handled(
                json!({"truncated":true,"results":[{"snippet":"not in errors"}],"sessions":[{"key":"private"}]}),
            )
        };
        assert!(matches!(
            first.validate_search_page(personal(&["a", "b"]), sensitive()),
            RpcDispatchOutcome::Handled(_)
        ));
        for changed in [
            personal(&["b", "a"]),
            personal(&["b"]),
            session_pins::View::Hidden,
            session_pins::View::Legacy,
        ] {
            let RpcDispatchOutcome::Error {
                code,
                message,
                details,
            } = first.validate_search_page(changed, sensitive())
            else {
                panic!("stale search leaked")
            };
            assert_eq!(code, 409);
            assert_eq!(message, "session scope changed; retry search");
            assert!(details.is_none());
        }
    }

    #[test]
    fn line_numbers_refer_only_to_visible_source_and_stop_at_48() {
        let mut cases = Vec::new();
        let terms = query_terms("moon").unwrap();
        for (text, expected) in [
            ("one\nmoon and moon\n\nmoon".to_owned(), vec![1, 3]),
            ("moon\n".repeat(64), (0..48usize).collect()),
            ("🌒\n".repeat(202) + " moon\nmoon", vec![202, 203]),
            ("moon".to_owned() + &"x".repeat(500) + "\nmoon", vec![0]),
            ("moon\n \r\n ☀️ blues\nmoon".to_owned(), vec![0, 3]),
        ] {
            let view = matched_excerpt(&text, &terms, true).unwrap();
            assert_eq!(view.match_lines, expected);
            assert!(matched_excerpt(&text, &terms, false)
                .unwrap()
                .match_lines
                .is_empty());
            let ranges = text
                .match_indices("moon")
                .map(|(at, s)| {
                    let start = text[..at].encode_utf16().count();
                    json!({"start":start,"end":start+s.encode_utf16().count()})
                })
                .collect::<Vec<_>>();
            cases.push(json!([text,ranges,{"snippet":view.snippet,"matchLines":view.match_lines}]));
        }
        println!("session-search-line-case:{}", json!(cases));
    }

    #[tokio::test]
    async fn lines_require_both_the_capability_and_a_projected_scope() {
        let rpc = RpcDispatcher::new();
        send(
            &rpc,
            "agent:main:main",
            "lunar",
            "one\nmoon\ntwo\nmoon",
            "chat.send",
        )
        .await;
        let req = |params| RpcRequestFrame {
            id: "lines".into(),
            method: "sessions.search".into(),
            params,
        };
        let mut cases = Vec::new();
        for (scope, cap) in [(true, true), (true, false), (false, true)] {
            let mut params = json!({"query":"moon"});
            if scope {
                params["scope"] = json!({});
            }
            let RpcDispatchOutcome::Handled(page) = rpc
                .search_page(&req(params), &session_pins::View::Legacy, cap)
                .await
            else {
                panic!("query")
            };
            assert_eq!(page["results"].as_array().unwrap().len(), 1);
            let hit = &page["results"][0];
            if scope && cap {
                assert_eq!(hit["matchLines"], json!([1, 3]));
            } else {
                assert!(hit.get("matchLines").is_none());
            }
            assert_eq!(page.get("sessions").is_some(), scope);
            cases.push(page);
        }
        println!("session-search-cap-case:{}", json!(cases));
    }

    #[test]
    fn search_terms_and_snippets_keep_source_spelling_and_safe_utf16_boundaries() {
        assert!(query_terms("\u{feff} \t").is_none());
        assert!(query_terms(&"🪐".repeat(2048)).is_some());
        assert!(query_terms(&"🪐".repeat(2049)).is_none());
        assert_eq!(
            query_terms("\u{feff}Moon\u{a0}night\tMOON").unwrap(),
            ["moon", "night"]
        );
        let q = query_terms("blue moon").unwrap();
        assert!(excerpt("blue daylight", &q).is_none());
        assert!(excerpt("moon / BLUE / blue", &q).is_some());
        let mut snippets = Vec::new();
        let samples = [
            ("𐐷 moon".to_owned(), "moon"),
            ("x".repeat(740) + "ﬃ / Moon", "moon"),
            ("x".repeat(520) + "e\u{301} ＭＯＯＮ", "moon"),
            ("A".repeat(499) + "🛰️ visible", "a"),
            ("a".repeat(360) + "🌐" + &"q".repeat(159) + "文字", "文字"),
            ("α".repeat(300) + "Łódź" + &"🌒".repeat(300), "łódź"),
            ("∴".repeat(640) + "KİT", "kit"),
            ("x".repeat(510) + "ß" + "💡", "💡"),
        ];
        for (text, query) in samples {
            let q = query_terms(query).unwrap();
            let Some((snippet, _)) = excerpt(&text, &q) else {
                assert_eq!(query, "kit");
                continue;
            };
            assert!(snippet.encode_utf16().count() <= 501);
            if query == "moon" && text.contains('ﬃ') {
                assert!(snippet.contains("ﬃ / Moon"));
            }
            if text.contains("ＭＯＯＮ") {
                assert!(snippet.ends_with("e\u{301} ＭＯＯＮ"));
            }
            let normalized = folded(&text);
            let at = normalized.find(&q[0]).unwrap();
            let (start, end) = focus_units(&text, &normalized, at, at + q[0].len()).unwrap();
            snippets.push(json!([text, start, end, snippet]));
        }
        assert_eq!(snippets.len(), 7);
        println!(
            "session-search-snippet-case:{}",
            serde_json::to_string(&snippets).unwrap()
        );
    }

    #[tokio::test]
    async fn scoped_matches_only_include_visible_returned_rows_and_current_pins() {
        let rpc = RpcDispatcher::new();
        let shared = "agent:main:session:shared";
        let secret = "agent:main:session:private";
        let quiet = "agent:main:session:unmatched";
        send(&rpc, shared, "shared", "dark sky", "chat.send").await;
        send(&rpc, secret, "one", "sky light and dark", "chat.send").await;
        send(&rpc, secret, "two", "dark night sky", "agent.assistant").await;
        send(&rpc, quiet, "unused", "only dark", "chat.send").await;
        read(&rpc, "sessions.patch", json!({"key":shared,"pinned":true})).await;
        {
            let mut map = rpc.sessions.entries.lock().await;
            let row = map.get_mut(secret).unwrap();
            row.auth_profile_override = Some("private-auth".to_owned());
            row.last_to = Some("private-route".to_owned());
        }
        let req = |params| RpcRequestFrame {
            id: "search".into(),
            method: "sessions.search".into(),
            params,
        };
        let search = req(json!({"scope":{"pinned":true},"query":"dark sky"}));
        let own = session_pins::View::personal(&[json!(format!("session:{secret}"))]);
        let RpcDispatchOutcome::Handled(page) = rpc.search_with_pins(&search, &own).await else {
            panic!("scoped reader")
        };
        assert_eq!(page["results"].as_array().unwrap().len(), 2);
        assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
        let row = &page["sessions"][0];
        assert_eq!(row["key"], secret);
        assert_eq!(row["pinned"], true);
        for denied in [
            "private-auth",
            "private-route",
            quiet,
            shared,
            "pinnedAt",
            "lastMessagePreview",
            "derivedTitle",
        ] {
            assert!(!page.to_string().contains(denied));
        }
        assert!(matches!(
            rpc.search_with_pins(&search, &session_pins::View::Hidden)
                .await,
            RpcDispatchOutcome::Error { code: 403, .. }
        ));
        let public = read(&rpc, "sessions.search", search.params.clone()).await;
        assert_eq!(public["sessions"][0]["key"], shared);
        let simple = req(json!({"query":"dark sky","limit":1,"scope":{}}));
        let RpcDispatchOutcome::Handled(limited) = rpc
            .search_with_pins(&simple, &session_pins::View::Hidden)
            .await
        else {
            panic!("hidden")
        };
        assert_eq!(limited["truncated"], true);
        assert_eq!(limited["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(
            limited["results"][0]["sessionKey"],
            limited["sessions"][0]["key"]
        );
        assert!(limited["sessions"][0].get("pinned").is_none());
        assert!(limited["sessions"][0].get("pinnedAt").is_none());
        let absent = read(
            &rpc,
            "sessions.search",
            json!({"query":"dark sky","scope":{"search":"unmatched"}}),
        )
        .await;
        assert_eq!(absent["sessions"], json!([]));
        assert_eq!(absent["results"], json!([]));
        let invalid = [
            json!({"pinned":null}),
            json!({"rowMode":"sidebar"}),
            json!({"ownerId":"x"}),
            json!({"limit":1}),
            json!({"archived":"invalid"}),
            json!({"includeLastMessage":true}),
        ];
        for scope in invalid {
            assert!(matches!(
                request(
                    &rpc,
                    "sessions.search",
                    json!({"query":"sky","scope":scope})
                )
                .await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        println!(
            "session-search-roster-case:{}",
            json!([page, limited, absent])
        );
    }

    #[test]
    fn unicode_excerpt_does_not_split_multibyte_text() {
        let text = "訪".repeat(500) + "ＮＩＧＨＴ 🌓";
        let (snippet, score) = excerpt(&text, &query_terms("night").unwrap()).unwrap();
        assert_eq!(score, 1);
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with("ＮＩＧＨＴ 🌓"));
    }
}
