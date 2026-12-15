//! Private feedback on an existing main-agent text conversation. The
//! principal is handed in by the authenticated v4 transport, never decoded
//! from RPC params. The server has no shared-resident membership database.
use super::chat_reads::projected_messages;
use super::local_chat::{check_agent, install};
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const REACTION_CAP: usize = 512;
const PENDING_CAP: usize = 32;
const PENDING_BYTES: usize = 256 * 1024;
type ResultOf<T> = Result<T, RpcDispatchOutcome>;
type Counts = BTreeMap<String, BTreeSet<String>>;

fn invalid(message: &str) -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request(message.to_owned())
}

// The local signed operator surface has no discussion provider. The
// upstream no-provider branch comes AFTER parameter and agent admission,
// but BEFORE a row lookup, title generation or any attempt to open a URL.
// Do not use this response to hide a provider failure or an invalid target.
fn discussion_without_provider(params: &Value) -> ResultOf<Value> {
    let malformed = || invalid("expected sessionKey and optionally agentId");
    let fields = params.as_object().ok_or_else(malformed)?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "sessionKey" | "agentId"))
    {
        return Err(malformed());
    }
    let key = fields
        .get("sessionKey")
        .and_then(Value::as_str)
        .ok_or_else(malformed)?;
    let agent = match fields.get("agentId") {
        None => None,
        Some(Value::String(id)) if id.len() <= 64 && id.trim() == id => Some(id.as_str()),
        _ => return Err(malformed()),
    };
    check_agent(key, agent).map_err(invalid)?;
    Ok(json!({"state": "none"}))
}

pub(crate) fn is_feedback(method: &str) -> bool {
    matches!(
        method,
        "session.typing"
            | "session.reactions.set"
            | "session.discussion.info"
            | "session.discussion.open"
            | "session.reactions.list"
            | "session.suggestions.add"
            | "session.suggestions.list"
            | "session.suggestions.resolve"
    )
}

/// Created by the WebSocket handshake only after the secret, proof,
/// scopes, nonce and role were verified. Not serialized or logged.
pub(crate) struct Principal {
    pub(crate) verified_key_id: String,
    pub(crate) admin: bool,
    pub(crate) writer: bool,
}

impl Principal {
    pub(super) fn actor(&self, session_id: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(b"local-session-device:v1");
        hash.update(self.verified_key_id.as_bytes());
        hash.update(session_id.as_bytes());
        format!(
            "local:{}",
            BASE64_URL_SAFE_NO_PAD.encode(&hash.finalize()[..18])
        )
    }
}

pub(super) struct Notice {
    pub(super) event: &'static str,
    pub(super) payload: Value,
    private_to: Option<(String, String)>,
}

impl Notice {
    pub(super) fn visible(&self, viewer: Option<&Principal>) -> bool {
        viewer.is_some_and(|p| {
            p.admin
                || self
                    .private_to
                    .as_ref()
                    .is_none_or(|(session, author)| p.actor(session) == *author)
        })
    }
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
struct Reaction {
    message_id: String,
    fingerprint: String,
    emoji: String,
    actor: String,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
struct Suggestion {
    id: String,
    author: String,
    text: String,
    created_at: u64,
}

#[derive(Default, Debug, Clone, serde::Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Feedback {
    reactions: Vec<Reaction>,
    pending: Vec<Suggestion>,
}

impl Feedback {
    pub(super) fn is_empty(&self) -> bool {
        self.reactions.is_empty() && self.pending.is_empty()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    session_key: String,
    agent_id: Option<String>,
    message_id: Option<String>,
    emoji: Option<String>,
    remove: Option<bool>,
    id: Option<String>,
    resolution: Option<String>,
    text: Option<String>,
}

enum Operation<'a> {
    React(&'a str, &'a str, bool),
    Reactions,
    Propose(&'a str),
    Suggestions,
    Resolve(&'a str, &'a str),
}

fn valid_emoji(value: &str) -> bool {
    use std::sync::LazyLock;
    // Keep this in step with gateway-protocol/src/reaction-emoji.ts. No
    // arbitrary joining marks, second emoji, control characters or prose.
    static EMOJI: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"\A(?:\p{Regional_Indicator}{2}|[#*0-9]\u{FE0F}?\u{20E3}|",
            r"\u{1F3F4}[\u{E0061}-\u{E007A}]+\u{E007F}|",
            r"\p{Extended_Pictographic}\u{FE0F}?\p{Emoji_Modifier}?",
            r"(?:\u{200D}\p{Extended_Pictographic}\u{FE0F}?\p{Emoji_Modifier}?)*)\z"
        ))
        .expect("constant emoji pattern")
    });
    value.chars().count() <= 32 && EMOJI.is_match(value)
}

impl Input {
    fn operation(&self, name: &str) -> ResultOf<Operation<'_>> {
        let token =
            |s: &str| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        match (
            name,
            self.message_id.as_deref(),
            self.emoji.as_deref(),
            self.remove,
            self.id.as_deref(),
            self.resolution.as_deref(),
            self.text.as_deref(),
        ) {
            ("session.reactions.list", None, None, None, None, None, None) => {
                Ok(Operation::Reactions)
            }
            ("session.suggestions.list", None, None, None, None, None, None) => {
                Ok(Operation::Suggestions)
            }
            ("session.reactions.set", Some(id), Some(emoji), remove, None, None, None)
                if token(id) && valid_emoji(emoji) =>
            {
                Ok(Operation::React(id, emoji, remove.unwrap_or(false)))
            }
            ("session.suggestions.add", None, None, None, None, None, Some(text))
                if !text.trim().is_empty()
                    && text.chars().count() <= 32_768
                    && !text.contains('\0') =>
            {
                Ok(Operation::Propose(text.trim()))
            }
            (
                "session.suggestions.resolve",
                None,
                None,
                None,
                Some(id),
                Some(choice @ ("edit" | "dismiss")),
                None,
            ) if token(id) => Ok(Operation::Resolve(id, choice)),
            ("session.suggestions.resolve", _, _, _, _, Some("send" | "queue"), _) => {
                Err(invalid("automatic suggestion dispatch is not supported"))
            }
            _ => Err(invalid("invalid local feedback, message or emoji")),
        }
    }
}

fn summary(items: Counts) -> Vec<Value> {
    items
        .into_iter()
        .map(|(emoji, actors)| {
            let ids = actors
                .into_iter()
                .map(|id| json!({"id":id}))
                .collect::<Vec<_>>();
            json!({"emoji":emoji,"count":ids.len(),"identities":ids})
        })
        .collect()
}

fn active_messages(row: &SessionEntry) -> HashMap<String, String> {
    let events = row
        .history
        .iter()
        .filter(|e| e.kind == SessionHistoryKind::Send)
        .cloned();
    projected_messages(events, 12_000)
        .into_iter()
        .filter_map(|message| {
            let id = message["id"].as_str()?;
            let mut digest = Sha256::new();
            for field in ["role", "timestamp", "content"] {
                let bytes = message[field].to_string();
                digest.update((bytes.len() as u64).to_le_bytes());
                digest.update(bytes.as_bytes());
            }
            Some((
                id.to_owned(),
                BASE64_URL_SAFE_NO_PAD.encode(digest.finalize()),
            ))
        })
        .collect()
}

impl Feedback {
    fn reactions(&self) -> BTreeMap<String, Vec<Value>> {
        let mut items = BTreeMap::<String, Counts>::new();
        for reaction in &self.reactions {
            items
                .entry(reaction.message_id.clone())
                .or_default()
                .entry(reaction.emoji.clone())
                .or_default()
                .insert(reaction.actor.clone());
        }
        items
            .into_iter()
            .map(|(key, v)| (key, summary(v)))
            .collect()
    }
}

fn react(
    row: &mut SessionEntry,
    actor: &str,
    id: &str,
    emoji: &str,
    remove: bool,
    hash: &str,
) -> ResultOf<(Value, Option<Notice>)> {
    let same = |r: &Reaction| r.message_id == id && r.actor == actor && r.emoji == emoji;
    let stored = &mut row.feedback.reactions;
    let changes = stored.iter().any(same) == remove;
    if changes {
        if remove {
            stored.retain(|r| !same(r));
        } else {
            if stored.len() >= REACTION_CAP {
                return Err(invalid("reaction limit reached"));
            }
            stored.push(Reaction {
                message_id: id.into(),
                actor: actor.into(),
                emoji: emoji.into(),
                fingerprint: hash.into(),
            });
        }
    }
    let list = row.feedback.reactions().remove(id).unwrap_or_default();
    let reason = if changes {
        "local-only reaction"
    } else {
        "reaction already in that state"
    };
    let response =
        json!({"messageId":id,"reactions":list,"mirror":{"status":"skipped","reason":reason}});
    let notice = changes.then(|| Notice {
        event: "session.reaction",
        private_to: None,
        payload: json!({"sessionKey":row.key,"agentId":"main","sessionId":row.session_id,
            "messageId":id,"emoji":emoji,"action":if remove{"removed"}else{"added"},
            "actor":{"id":actor,"type":"human"},"reactions":list}),
    });
    Ok((response, notice))
}

fn suggestion(row: &SessionEntry, s: &Suggestion, state: &str) -> Value {
    json!({"id":s.id,"author":{"type":"human","id":s.author},"sessionKey":row.key,
        "agentId":"main","text":s.text,"createdAt":s.created_at,"state":state})
}

fn apply(
    row: &mut SessionEntry,
    principal: &Principal,
    op: Operation<'_>,
) -> ResultOf<(Value, Option<Notice>)> {
    let actor = principal.actor(&row.session_id);
    let can_see = |s: &Suggestion| principal.admin || s.author == actor;
    let (item, state, action) = match op {
        Operation::React(..) | Operation::Reactions => {
            // Never reattach a reaction to the wrong text after a rewind
            // or when an upstream request ID is reused.
            let active = active_messages(row);
            row.feedback
                .reactions
                .retain(|r| active.get(&r.message_id) == Some(&r.fingerprint));
            if let Operation::React(id, emoji, remove) = op {
                let hash = active.get(id).ok_or_else(|| invalid("unknown message"))?;
                return react(row, &actor, id, emoji, remove, hash);
            }
            return Ok((
                json!({"sessionId":row.session_id,"reactions":row.feedback.reactions()}),
                None,
            ));
        }
        Operation::Suggestions => {
            let suggestions = row
                .feedback
                .pending
                .iter()
                .filter(|s| can_see(s))
                .map(|s| suggestion(row, s, "pending"))
                .collect::<Vec<_>>();
            return Ok((
                json!({"suggestions":suggestions,"role":if principal.admin{"admin"}else{"member"}}),
                None,
            ));
        }
        Operation::Propose(text) => {
            let pending = &mut row.feedback.pending;
            if pending.len() >= PENDING_CAP
                || text.len() + pending.iter().map(|s| s.text.len()).sum::<usize>() > PENDING_BYTES
            {
                return Err(invalid("pending suggestion limit reached"));
            }
            let mut nonce = [0u8; 16];
            getrandom::getrandom(&mut nonce)
                .map_err(|_| RpcDispatchOutcome::internal_error("no suggestion ID"))?;
            let s = Suggestion {
                id: BASE64_URL_SAFE_NO_PAD.encode(nonce),
                author: actor.clone(),
                created_at: now_ms(),
                text: text.into(),
            };
            pending.push(s.clone());
            (s, "pending", "added")
        }
        Operation::Resolve(id, choice) => {
            let pending = &mut row.feedback.pending;
            let index = pending
                .iter()
                .position(|v| v.id == id && can_see(v))
                .ok_or_else(|| invalid("pending suggestion not found"))?;
            let state = if choice == "edit" {
                "accepted"
            } else {
                "dismissed"
            };
            (pending.remove(index), state, "resolved")
        }
    };
    let view = suggestion(row, &item, state);
    let notice = Notice {
        event: "session.suggestion",
        private_to: Some((row.session_id.clone(), item.author)),
        payload: json!({"action":action,"suggestion":view}),
    };
    Ok((json!({"suggestion":view}), Some(notice)))
}

impl RpcDispatcher {
    pub(crate) async fn handle_feedback(
        &self,
        req: &RpcRequestFrame,
        proof: Option<&Principal>,
    ) -> RpcDispatchOutcome {
        let Some(principal) = proof else {
            return invalid("feedback requires a signed authenticated v4 operator");
        };
        match self.feedback(req, principal).await {
            Ok(answer) => RpcDispatchOutcome::Handled(answer),
            Err(err) => err,
        }
    }

    async fn feedback(&self, req: &RpcRequestFrame, principal: &Principal) -> ResultOf<Value> {
        let method = normalize(&req.method);
        match method.as_str() {
            "session.discussion.open" if !principal.admin && !principal.writer => {
                return Err(invalid("discussion open requires operator.write"));
            }
            "session.discussion.info" | "session.discussion.open" => {
                return discussion_without_provider(&req.params);
            }
            "session.typing" => return self.typing(req, principal).await,
            _ => {}
        }
        let input = self.session_params::<Input>(req).await?;
        let op = input.operation(&method)?;
        let key = check_agent(&input.session_key, input.agent_id.as_deref()).map_err(invalid)?;
        let runtime = self.sessions.runtime.lock().await;
        let mut entries = self.sessions.entries.lock().await;
        let mut row = entries
            .get(&key)
            .cloned()
            .ok_or_else(|| invalid("unknown session"))?;
        let (reply, notice) = apply(&mut row, principal, op)?;
        if let Some(notice) = notice {
            install(&runtime, &mut entries, row).map_err(RpcDispatchOutcome::internal_error)?;
            self.sessions.events.feedback(key, notice);
        }
        Ok(reply)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Typing {
    session_key: String,
    session_id: String,
    agent_id: Option<String>,
    typing: bool,
    preview: Option<String>,
    cursor: Option<usize>,
}

#[derive(Default)]
pub(super) struct TypingLimits {
    active: std::sync::Mutex<HashMap<String, std::time::Instant>>,
}

impl TypingLimits {
    fn admit(&self, actor: &str, typing: bool, preview: bool, now: std::time::Instant) -> bool {
        let Ok(mut recent) = self.active.lock() else {
            return false;
        };
        recent.retain(|_, t| now.saturating_duration_since(*t) < Duration::from_millis(2500));
        if !typing {
            return recent.remove(actor).is_some();
        }
        let min = Duration::from_millis(if preview { 250 } else { 1000 });
        if recent
            .get(actor)
            .is_some_and(|t| now.saturating_duration_since(*t) < min)
            || (recent.len() >= 2048 && !recent.contains_key(actor))
        {
            return false;
        }
        recent.insert(actor.to_owned(), now);
        true
    }
}

impl RpcDispatcher {
    async fn typing(&self, req: &RpcRequestFrame, principal: &Principal) -> ResultOf<Value> {
        let p = self.session_params::<Typing>(req).await?;
        let key = check_agent(&p.session_key, p.agent_id.as_deref()).map_err(invalid)?;
        if p.session_id.trim().is_empty()
            || p.session_id.len() > 512
            || p.preview
                .as_ref()
                .is_some_and(|s| s.chars().count() > 400 || s.contains('\0'))
            || p.cursor.is_some_and(|c| {
                c > 800
                    || p.preview
                        .as_ref()
                        .is_none_or(|s| c > s.encode_utf16().count())
            })
        {
            return Err(invalid("invalid typing target, cursor or preview"));
        }
        let entries = self.sessions.entries.lock().await;
        let row = entries
            .get(&key)
            .ok_or_else(|| invalid("unknown session"))?;
        let actor = principal.actor(&row.session_id);
        if row.session_id != p.session_id
            || !self.sessions.events.typing.admit(
                &actor,
                p.typing,
                p.preview.as_ref().is_some_and(|s| !s.is_empty()),
                std::time::Instant::now(),
            )
        {
            return Ok(json!({"ok":true,"broadcast":false}));
        }
        let mut event = json!({"sessionKey":row.key,"sessionId":row.session_id,"agentId":"main",
            "actor":{"type":"human","id":actor},"typing":p.typing,"ts":now_ms()});
        if p.typing {
            if let Some(text) = p.preview {
                event["preview"] = json!(text);
            }
            if let Some(c) = p.cursor {
                event["cursor"] = json!(c);
            }
        }
        let broadcast = self.sessions.events.feedback(
            key,
            Notice {
                event: "session.typing",
                payload: event,
                private_to: None,
            },
        );
        Ok(json!({"ok":true,"broadcast":broadcast}))
    }
}
#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, send};
    use super::super::session_streams::Streams;
    use super::super::tests::patch_config;
    use super::*;

    fn principal(key: &str) -> Principal {
        Principal {
            verified_key_id: key.repeat(64),
            writer: false,
            admin: false,
        }
    }
    fn frame(method: &str, args: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "feedback".into(),
            method: method.into(),
            params: args,
        }
    }
    async fn call(rpc: &RpcDispatcher, device: &Principal, method: &str, args: Value) -> Value {
        match rpc
            .handle_feedback(&frame(method, args), Some(device))
            .await
        {
            RpcDispatchOutcome::Handled(v) => v,
            RpcDispatchOutcome::Error { message, .. } => panic!("{method}: {message}"),
            _ => panic!("missing method"),
        }
    }
    #[tokio::test]
    async fn no_provider_does_not_look_up_or_create_discussion_targets() {
        let rpc = RpcDispatcher::new();
        let reader = principal("a");
        let writer = Principal {
            writer: true,
            ..principal("b")
        };
        let admin = Principal {
            admin: true,
            ..principal("c")
        };
        let mut fixtures = Vec::new();
        for (method, actor) in [
            ("session.discussion.info", &reader),
            ("session.discussion.open", &writer),
        ] {
            for params in [
                json!({"sessionKey":"main"}),
                json!({"sessionKey":"main","agentId":"main"}),
                json!({"sessionKey":"agent:main:main"}),
                json!({"sessionKey":"agent:main:session:unopened"}),
                json!({"sessionKey":"agent:main:session:unopened","agentId":"MAIN"}),
                json!({"sessionKey":"agent:main:webchat:dm:user_123","agentId":"main"}),
            ] {
                let result = call(&rpc, actor, method, params.clone()).await;
                assert_eq!(result, json!({"state":"none"}));
                fixtures.push(json!([method, params, result]));
            }
        }
        assert_eq!(
            call(
                &rpc,
                &admin,
                "session.discussion.open",
                json!({"sessionKey":"main"})
            )
            .await,
            json!({"state":"none"})
        );
        assert!(rpc.sessions.entries.lock().await.is_empty());
        let results: Vec<_> = fixtures.iter().map(|f| &f[2]).collect();
        println!("no-discussion-result-samples:{}", json!(results));
        println!("no-discussion-provider-fixture:{}", json!(fixtures));
    }

    #[tokio::test]
    async fn no_provider_never_bypasses_identity_write_or_agent_checks() {
        let rpc = RpcDispatcher::new();
        let reader = principal("a");
        let writer = Principal {
            writer: true,
            ..principal("b")
        };
        for method in ["session.discussion.info", "session.discussion.open"] {
            let valid = frame(method, json!({"sessionKey":"main"}));
            assert!(matches!(
                rpc.handle_feedback(&valid, None).await,
                RpcDispatchOutcome::Error { .. }
            ));
            if method == "session.discussion.open" {
                assert!(matches!(
                    rpc.handle_feedback(&valid, Some(&reader)).await,
                    RpcDispatchOutcome::Error { .. }
                ));
            }
            for params in [
                json!(null),
                json!([]),
                json!({}),
                json!({"sessionKey":42}),
                json!({"sessionKey":""}),
                json!({"sessionKey":" "}),
                json!({"sessionKey":"agent:other:main"}),
                json!({"sessionKey":"main","agentId":"other"}),
                json!({"sessionKey":"agent:other:main","agentId":"main"}),
                json!({"sessionKey":"agent:main:session:missing","agentId":"other"}),
                json!({"sessionKey":"main","agentId":null}),
                json!({"sessionKey":"main","agentId":""}),
                json!({"sessionKey":"main","agentId":false}),
                json!({"sessionKey":"main","agentId":" main"}),
                json!({"sessionKey":"main","actor":"operator.admin"}),
                json!({"sessionKey":"main","openUrl":"https://invalid.example/"}),
                json!({"sessionKey":"agent:main:session:../not-local"}),
                json!({"sessionKey":format!("agent:main:session:{}","w".repeat(513))}),
            ] {
                assert!(
                    matches!(
                        rpc.handle_feedback(&frame(method, params.clone()), Some(&writer))
                            .await,
                        RpcDispatchOutcome::Error { .. }
                    ),
                    "unexpected acceptance of {params}"
                );
            }
        }
        assert!(rpc.sessions.entries.lock().await.is_empty());
    }

    async fn subscribe(rpc: &RpcDispatcher, device: Option<Principal>) -> Streams {
        let mut sub = Streams::for_device(device);
        let req = frame("sessions.messages.subscribe", json!({"key":"main"}));
        assert!(matches!(
            rpc.handle_subscription(&req, Some(&mut sub)).await,
            RpcDispatchOutcome::Handled(_)
        ));
        sub
    }
    async fn notice(stream: &mut Streams) -> Value {
        let events = tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(events.len(), 1);
        events[0].clone()
    }

    #[test]
    fn checks_a_single_emoji_sequence() {
        for x in ["👍", "👍🏽", "🧑‍💻", "✏️", "1️⃣", "🇬🇧", "❤️", "👨‍👩‍👧‍👦"]
        {
            assert!(valid_emoji(x), "{x}");
        }
        for x in [
            "",
            " ",
            "text",
            "1",
            "🇬",
            "👍👍",
            "🇬🇧🇺🇸",
            "😊\n",
            "👍‍",
            "🏽",
            "a👋",
        ] {
            assert!(!valid_emoji(x), "{x}");
        }
        assert!(!valid_emoji(&"👍‍".repeat(20)));
    }

    #[tokio::test]
    async fn authenticated_targets_only_and_no_implicit_reaction_delivery() {
        let rpc = RpcDispatcher::new();
        send(&rpc, "agent:main:main", "x", "text", "chat.local").await;
        let a = principal("a");
        let b = principal("b");
        let mut signed = subscribe(&rpc, Some(principal("a"))).await;
        let mut unsigned = subscribe(&rpc, None).await;
        let name = "session.reactions.set";
        let p = json!({"sessionKey":"main","messageId":"x","emoji":"👍🏽"});
        assert!(matches!(
            rpc.handle_request(&frame(name, p.clone())).await,
            RpcDispatchOutcome::Error { .. }
        ));
        let added = call(&rpc, &a, name, p.clone()).await;
        assert_eq!(added["reactions"][0]["count"], 1);
        assert_eq!(added["mirror"]["status"], "skipped");
        let event = notice(&mut signed).await;
        assert_eq!(event["event"], "session.reaction");
        assert_eq!(event["payload"]["action"], "added");
        assert!(!event.to_string().contains(&a.verified_key_id));
        assert!(
            tokio::time::timeout(Duration::from_millis(15), unsigned.next())
                .await
                .is_err()
        );
        let again = call(&rpc, &a, name, p.clone()).await;
        assert_eq!(again["reactions"], added["reactions"]);
        let both = call(&rpc, &b, name, p.clone()).await;
        assert_eq!(both["reactions"][0]["count"], 2);
        assert_eq!(
            notice(&mut signed).await["payload"]["reactions"][0]["count"],
            2
        );
        let mut remove = p.clone();
        remove["remove"] = json!(true);
        let removed = call(&rpc, &a, name, remove).await;
        let rows = call(
            &rpc,
            &a,
            "session.reactions.list",
            json!({"sessionKey":"main"}),
        )
        .await;
        assert_eq!(removed["reactions"], rows["reactions"]["x"]);
        assert_eq!(rows["reactions"]["x"][0]["count"], 1);
        assert_eq!(notice(&mut signed).await["payload"]["action"], "removed");
        println!(
            "reaction-fixture:{}",
            json!([added, rows, removed, event["payload"]])
        );
        for (k, v) in [
            ("actor", "fake"),
            ("agentId", "other"),
            ("messageId", "other"),
            ("emoji", "hello"),
        ] {
            let mut invalid = p.clone();
            invalid[k] = json!(v);
            assert!(matches!(
                rpc.handle_feedback(&frame(name, invalid), Some(&a)).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        let mut entries = rpc.sessions.entries.lock().await;
        entries
            .get_mut("agent:main:main")
            .unwrap()
            .history
            .front_mut()
            .unwrap()
            .text = Some("replaced".into());
        drop(entries);
        assert_eq!(
            call(
                &rpc,
                &b,
                "session.reactions.list",
                json!({"sessionKey":"main"})
            )
            .await["reactions"],
            json!({})
        );
    }

    #[tokio::test]
    async fn pending_text_is_private_durable_and_not_a_send_request() {
        let root =
            std::env::temp_dir().join(format!("feedback-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("sessions.json");
        let cfg = json!({"session":{"storePath":path}});
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, cfg.clone()).await;
        rpc.sync_session_runtime_from_config().await.unwrap();
        send(
            &rpc,
            "agent:main:main",
            "x",
            "existing question",
            "chat.local",
        )
        .await;
        let a = principal("a");
        let b = principal("b");
        let admin = Principal {
            admin: true,
            ..principal("c")
        };
        let mut signed = subscribe(&rpc, Some(principal("a"))).await;
        let mut other = subscribe(&rpc, Some(principal("b"))).await;
        let session = json!({"sessionKey":"main"});
        let add = "session.suggestions.add";
        let list = "session.suggestions.list";
        let resolve = "session.suggestions.resolve";
        let proposed = call(
            &rpc,
            &a,
            add,
            json!({"sessionKey":"main","text":"private proposal"}),
        )
        .await;
        let item = &proposed["suggestion"];
        let added = notice(&mut signed).await;
        assert_eq!(added["event"], "session.suggestion");
        assert_eq!(added["payload"]["suggestion"], *item);
        assert!(
            tokio::time::timeout(Duration::from_millis(15), other.next())
                .await
                .is_err()
        );
        assert_eq!(
            call(&rpc, &b, list, session.clone()).await["suggestions"],
            json!([])
        );
        assert_eq!(
            call(&rpc, &admin, list, session.clone()).await["suggestions"][0],
            *item
        );
        assert!(!read(&rpc, "sessions.get", json!({"key":"main"}))
            .await
            .to_string()
            .contains("private proposal"));
        let fresh = RpcDispatcher::new();
        patch_config(&fresh, cfg).await;
        let page = call(&fresh, &a, list, session.clone()).await;
        assert_eq!(page["suggestions"][0], *item);
        let request = json!({"sessionKey":"main","id":item["id"],"resolution":"edit"});
        for (who, action) in [(&a, "send"), (&a, "queue"), (&b, "edit"), (&b, "dismiss")] {
            let mut p = request.clone();
            p["resolution"] = json!(action);
            assert!(matches!(
                fresh.handle_feedback(&frame(resolve, p), Some(who)).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        let resolved = call(&fresh, &a, resolve, request.clone()).await;
        assert_eq!(resolved["suggestion"]["state"], "accepted");
        assert!(matches!(
            fresh
                .handle_feedback(&frame(resolve, request), Some(&a))
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert_eq!(
            call(&fresh, &a, list, session.clone()).await["suggestions"],
            json!([])
        );
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("private proposal"));
        println!(
            "proposal-fixture:{}",
            json!([proposed, page, resolved, added["payload"]])
        );
        let stored = call(
            &fresh,
            &a,
            add,
            json!({"sessionKey":"main","text":"another draft"}),
        )
        .await;
        let clear = call(
            &fresh,
            &admin,
            resolve,
            json!({"sessionKey":"main","id":stored["suggestion"]["id"],"resolution":"dismiss"}),
        )
        .await;
        assert_eq!(clear["suggestion"]["state"], "dismissed");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn typing_clock_is_scoped_bounded_and_does_not_record_preview() {
        let now = std::time::Instant::now();
        let gate = TypingLimits::default();
        assert!(gate.admit("sender1", true, true, now));
        assert!(!gate.admit("sender1", true, true, now + Duration::from_millis(249)));
        assert!(gate.admit("sender1", true, true, now + Duration::from_millis(250)));
        assert!(gate.admit("sender2", true, false, now + Duration::from_millis(250)));
        assert!(!gate.admit("sender2", true, false, now + Duration::from_millis(999)));
        assert!(gate.admit("sender1", false, false, now + Duration::from_secs(1)));
        assert!(!gate.admit("sender1", false, false, now + Duration::from_secs(1)));
        assert!(!gate.admit("sender2", false, false, now + Duration::from_secs(3)));
    }

    #[tokio::test]
    async fn typing_rejects_stale_sessions_and_never_enters_history() {
        let rpc = RpcDispatcher::new();
        send(&rpc, "agent:main:main", "x", "hello", "chat.local").await;
        let a = principal("a");
        let mut sub = subscribe(&rpc, Some(principal("b"))).await;
        let mut unsigned = subscribe(&rpc, None).await;
        let id = rpc.sessions.entries.lock().await["agent:main:main"]
            .session_id
            .clone();
        let req = json!({"sessionKey":"main","sessionId":id,"typing":true,"preview":"uncommitted text","cursor":3});
        let method = "session.typing";
        let answer = call(&rpc, &a, method, req.clone()).await;
        assert_eq!(answer["broadcast"], true);
        let pushed = notice(&mut sub).await;
        assert_eq!(pushed["event"], method);
        assert_eq!(pushed["payload"]["preview"], "uncommitted text");
        assert!(
            tokio::time::timeout(Duration::from_millis(15), unsigned.next())
                .await
                .is_err()
        );
        let mut clear = req.clone();
        clear["typing"] = json!(false);
        let done = call(&rpc, &a, method, clear).await;
        assert_eq!(done["broadcast"], true);
        let stopped = notice(&mut sub).await;
        assert!(stopped["payload"].get("preview").is_none());
        assert!(!read(&rpc, "sessions.get", json!({"key":"main"}))
            .await
            .to_string()
            .contains("uncommitted"));
        assert!(rpc.sessions.entries.lock().await["agent:main:main"]
            .feedback
            .is_empty());
        let mut stale = req.clone();
        stale["sessionId"] = json!("not-current");
        assert_eq!(call(&rpc, &a, method, stale).await["broadcast"], false);
        let mut invalid = req;
        invalid["cursor"] = json!(801);
        assert!(matches!(
            rpc.handle_feedback(&frame(method, invalid), Some(&a)).await,
            RpcDispatchOutcome::Error { .. }
        ));
        println!(
            "typing-fixture:{}",
            json!([answer, pushed["payload"], done, stopped["payload"]])
        );
    }
}
