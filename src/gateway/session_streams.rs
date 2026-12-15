//! Per-WebSocket subscriptions. No ambient message-body audience, no
//! transcript bodies in list notifications, no unbounded per-client queues.
use super::*;
use tokio::sync::broadcast;

const CAPACITY: usize = 64;
const SUBSCRIPTIONS: usize = 64;

struct Update {
    serial: u64,
    key: Option<String>,
    reason: &'static str,
    message: Option<Value>,
    notice: Option<session_feedback::Notice>,
    personal: Option<(String, String)>,
    at: u64,
}

pub(super) struct Publisher {
    next: AtomicU64,
    pub(super) typing: session_feedback::TypingLimits,
    events: broadcast::Sender<Arc<Update>>,
}

impl Publisher {
    pub(super) fn new() -> Self {
        Self {
            next: AtomicU64::new(1),
            typing: Default::default(),
            events: broadcast::channel(CAPACITY).0,
        }
    }

    fn publish(&self, key: Option<String>, reason: &'static str, message: Option<Value>) {
        if self.events.receiver_count() == 0 {
            return;
        }
        let serial = self.next.fetch_add(1, Ordering::SeqCst);
        let _ = self.events.send(Arc::new(Update {
            serial,
            key,
            reason,
            message,
            notice: None,
            personal: None,
            at: now_ms(),
        }));
    }

    pub(super) fn feedback(&self, key: String, notice: session_feedback::Notice) -> bool {
        if self.events.receiver_count() == 0 {
            return false;
        }
        let serial = self.next.fetch_add(1, Ordering::SeqCst);
        self.events
            .send(Arc::new(Update {
                serial,
                key: Some(key),
                reason: "feedback",
                message: None,
                notice: Some(notice),
                personal: None,
                at: now_ms(),
            }))
            .is_ok()
    }

    pub(super) fn involvement_changed(&self, key: String, session_id: String, actor: String) {
        if self.events.receiver_count() == 0 {
            return;
        }
        let serial = self.next.fetch_add(1, Ordering::SeqCst);
        let _ = self.events.send(Arc::new(Update {
            serial,
            key: Some(key),
            reason: "involvement",
            message: None,
            notice: None,
            personal: Some((session_id, actor)),
            at: now_ms(),
        }));
    }

    pub(super) fn changed(&self, reason: &'static str, key: Option<&str>) {
        self.publish(key.map(str::to_owned), reason, None)
    }

    pub(super) fn local_message(&self, row: &SessionEntry) {
        if self.events.receiver_count() == 0 {
            return;
        }
        let Some(last) = row.history.back() else {
            return;
        };
        if last.kind != SessionHistoryKind::Send
            || !matches!(
                last.source.as_deref(),
                Some("chat.local" | "agent.assistant.local")
            )
        {
            return;
        }
        let Some(message) = chat_reads::projected_messages(
            row.history
                .iter()
                .filter(|e| e.kind == SessionHistoryKind::Send)
                .cloned(),
            12000,
        )
        .pop() else {
            return;
        };
        let data = json!({"sessionKey":row.key,"agentId":"main","sessionId":row.session_id,
            "messageId":message["id"], "message":message});
        self.publish(Some(row.key.clone()), "message", Some(data));
    }
}

#[derive(Default)]
pub(crate) struct Streams {
    pub(crate) principal: Option<session_feedback::Principal>,
    pub(crate) viewer: Option<involvement::Viewer>,
    receiver: Option<broadcast::Receiver<Arc<Update>>>,
    catalog: Option<u64>,
    observer_start: Option<u64>,
    keys: HashMap<(String, Option<String>), u64>,
}

impl Streams {
    pub(crate) fn for_device(principal: Option<session_feedback::Principal>) -> Self {
        Self {
            principal,
            ..Self::default()
        }
    }

    pub(crate) async fn next(&mut self) -> Result<Vec<Value>, ()> {
        loop {
            let Some(reader) = self.receiver.as_mut() else {
                return std::future::pending().await;
            };
            // A slow client needs to reconnect and read fresh history, not
            // silently continue after dropping arbitrary messages.
            let update = reader.recv().await.map_err(|_| ())?;
            if update.reason == "store" {
                return Err(());
            }
            let roster = self.catalog.is_some_and(|start| start <= update.serial);
            let watching = update.key.as_ref().is_some_and(|k| {
                self.keys
                    .iter()
                    .any(|((key, _), start)| key == k && *start <= update.serial)
            });
            // A refresh for a personal filter is private even from other
            // administrators watching the same session. Never send the
            // filter state or its identifier on the shared event stream.
            if let Some((session_id, actor)) = &update.personal {
                if self
                    .viewer
                    .as_ref()
                    .is_none_or(|v| v.key(session_id) != *actor)
                {
                    continue;
                }
            }
            if let Some(notice) = &update.notice {
                if watching && notice.visible(self.principal.as_ref()) {
                    return Ok(vec![
                        json!({"type":"event","event":notice.event,"payload":notice.payload}),
                    ]);
                }
                continue;
            }
            let mut frames = Vec::new();
            if watching {
                if let Some(message) = &update.message {
                    frames
                        .push(json!({"type":"event","event":"session.message","payload":message}));
                }
            }
            if roster || (watching && update.message.is_none()) {
                let mut meta = json!({"ts":update.at,"reason":update.reason});
                if let Some(key) = &update.key {
                    meta["sessionKey"] = json!(key);
                }
                if update.reason == "compact" {
                    meta["compacted"] = json!(true);
                }
                if update.key.is_some()
                    && matches!(
                        update.reason,
                        "rewind" | "branch-switch" | "delete" | "reset" | "compact"
                    )
                {
                    meta["historyReset"] = json!(true);
                }
                frames.push(json!({"type":"event","event":"sessions.changed","payload":meta}));
            }
            if let Some(digest) = self.observer_digest(&update, watching, roster) {
                frames.push(digest);
            }
            if !frames.is_empty() {
                return Ok(frames);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MessageParams {
    key: String,
    agent_id: Option<String>,
    subscription_id: Option<String>,
    initial_history: Option<Value>,
}

impl RpcDispatcher {
    pub(crate) async fn handle_subscription(
        &self,
        req: &RpcRequestFrame,
        stream: Option<&mut Streams>,
    ) -> RpcDispatchOutcome {
        self.subscribe_with_pins(req, stream, &session_pins::View::Legacy)
            .await
    }
    pub(crate) async fn subscribe_with_pins(
        &self,
        req: &RpcRequestFrame,
        stream: Option<&mut Streams>,
        pins: &session_pins::View,
    ) -> RpcDispatchOutcome {
        let Some(stream) = stream else {
            return RpcDispatchOutcome::bad_request(
                "subscriptions require a live authenticated v4 WebSocket",
            );
        };
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session store unavailable");
        }
        let publisher = &self.sessions.events;
        if stream.receiver.is_none() {
            stream.receiver = Some(publisher.events.subscribe());
        }
        let baseline = publisher.next.load(Ordering::SeqCst);
        let result = self
            .configure_subscription(req, stream, baseline, pins)
            .await;
        if stream.catalog.is_none() && stream.keys.is_empty() {
            stream.receiver = None;
        }
        result
    }

    async fn configure_subscription(
        &self,
        req: &RpcRequestFrame,
        stream: &mut Streams,
        start: u64,
        pins: &session_pins::View,
    ) -> RpcDispatchOutcome {
        let method = normalize(&req.method);
        if method == "sessions.subscribe" {
            let Some(mut params) = req.params.as_object().cloned() else {
                return RpcDispatchOutcome::bad_request("expected subscription parameters");
            };
            if params
                .remove("includeMessageBodies")
                .is_some_and(|v| v != false)
            {
                return RpcDispatchOutcome::bad_request(
                    "subscribe to a specific session for message bodies",
                );
            }
            let mut answer = json!({"subscribed":true});
            if !params.is_empty() {
                let list = RpcRequestFrame {
                    id: req.id.clone(),
                    method: "sessions.list".into(),
                    params: Value::Object(params),
                };
                answer["list"] = match self
                    .list_for_viewer(&list, pins, stream.viewer.as_ref())
                    .await
                {
                    RpcDispatchOutcome::Handled(value) => value,
                    other => return other,
                };
            }
            stream.catalog = Some(start);
            return RpcDispatchOutcome::Handled(answer);
        }
        let input: MessageParams = match session_ops::parse(req) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let key = match local_chat::check_agent(&input.key, input.agent_id.as_deref()) {
            Ok(key) => key,
            Err(error) => return RpcDispatchOutcome::bad_request(error),
        };
        if input.subscription_id.as_ref().is_some_and(|v| {
            v.trim().is_empty() || v.encode_utf16().count() > 128 || v.chars().any(char::is_control)
        }) {
            return RpcDispatchOutcome::bad_request("invalid subscriptionId");
        }
        let token = (key.clone(), input.subscription_id);
        if method == "sessions.messages.unsubscribe" {
            if input.initial_history.is_some() {
                return RpcDispatchOutcome::bad_request("unexpected history input");
            }
            // Unnamed clients must not cancel an independent named view.
            stream.keys.remove(&token);
            return RpcDispatchOutcome::Handled(json!({"subscribed":false,"key":key}));
        }
        if method != "sessions.messages.subscribe" {
            return RpcDispatchOutcome::bad_request("unknown session subscription");
        }
        if !stream.keys.contains_key(&token) && stream.keys.len() >= SUBSCRIPTIONS {
            return RpcDispatchOutcome::bad_request("too many subscribed sessions");
        }
        let mut result = json!({"subscribed":true,"key":key,"agentId":"main"});
        if let Some(args) = input.initial_history {
            let Value::Object(mut params) = args else {
                return RpcDispatchOutcome::bad_request("expected initial history parameters");
            };
            if params.iter().any(|(k, v)| {
                !matches!(
                    k.as_str(),
                    "cursor" | "limit" | "maxBytes" | "toolResultMaxChars"
                ) || v.is_null()
            }) {
                return RpcDispatchOutcome::bad_request("unsupported initial history option");
            }
            params.insert("sessionKey".into(), json!(key));
            params.insert("agentId".into(), json!("main"));
            let request = RpcRequestFrame {
                id: req.id.clone(),
                method: "chat.startup".into(),
                params: Value::Object(params),
            };
            match self.handle_chat_history(&request).await {
                RpcDispatchOutcome::Handled(payload) => {
                    result["initialHistory"] = json!({"ok":true,"payload":payload})
                }
                other => return other,
            }
        }
        stream.keys.entry(token).or_insert(start);
        RpcDispatchOutcome::Handled(result)
    }
}

impl RpcDispatcher {
    pub(crate) fn invalidate_subscription_rows(&self, req: &RpcRequestFrame, result: &Value) {
        let method = normalize(&req.method);
        let reason = match method.as_str() {
            "sessions.groups.create"
            | "sessions.groups.put"
            | "sessions.groups.update"
            | "sessions.groups.rename"
            | "sessions.groups.delete" => {
                self.sessions.events.changed("groups", None);
                return;
            }
            "sessions.create" => "new",
            "sessions.fork" => "fork",
            "sessions.patch" => "patch",
            "sessions.patchmany" => {
                if result["outcomes"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|o| o["ok"] == true))
                {
                    self.sessions.events.changed("patch", None);
                }
                return;
            }
            "sessions.reset" => "reset",
            // These RPCs also return successful, non-mutating results. A
            // transport success alone is not permission to reset any view.
            "sessions.delete" if result["deleted"] == true => "delete",
            "sessions.compact" if result["compacted"] == true => "compact",
            "sessions.branches.switch" => "branch-switch",
            "sessions.rewind" => "rewind",
            _ => return,
        };
        let key = result["sessionKey"]
            .as_str()
            .or_else(|| result["key"].as_str())
            .or_else(|| req.params["key"].as_str())
            .or_else(|| req.params["sessionKey"].as_str())
            .map(canonicalize_session_key);
        if let Some(k) = key.as_deref().filter(|s| !s.is_empty() && s.len() <= 512) {
            self.sessions.events.changed(reason, Some(k));
            if reason == "delete" {
                // Roster subscribers refresh the list after the keyed
                // removal. Do not reset unrelated message subscribers.
                self.sessions.events.changed("delete", None);
            }
        } else {
            self.sessions.events.changed("update", None);
        }
    }
}

// Visibility is local to the active authenticated socket. It does not
// create a subscription, and no status is cached for later replay.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Visibility {
    visible: bool,
}

pub(crate) fn observes(name: &str) -> bool {
    name.trim()
        .eq_ignore_ascii_case("sessions.observer.visibility")
}

impl RpcDispatcher {
    pub(crate) fn observer_visibility<T>(
        &self,
        req: &RpcRequestFrame,
        stream: &mut Streams,
        live: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        let unavailable = || RpcDispatchOutcome::internal_error("session observer unavailable");
        if !observes(&req.method)
            || !stream
                .principal
                .as_ref()
                .is_some_and(|p| tool_usage::hex64(&p.verified_key_id))
        {
            return unavailable();
        }
        if !req.params.is_object() {
            return RpcDispatchOutcome::bad_request("invalid sessions.observer.visibility params");
        }
        let Ok(Visibility { visible }) = serde_json::from_value(req.params.clone()) else {
            return RpcDispatchOutcome::bad_request("invalid sessions.observer.visibility params");
        };
        let Some(_guard) = live() else {
            return unavailable();
        };
        if visible {
            // Identical updates must not drop a digest already in the queue.
            stream
                .observer_start
                .get_or_insert_with(|| self.sessions.events.next.load(Ordering::SeqCst));
        } else {
            stream.observer_start = None;
        }
        RpcDispatchOutcome::Handled(json!({"ok":true}))
    }
}

impl Streams {
    // Deliberately a narrower service than upstream's model-driven observer:
    // only a successfully committed local assistant reply is a known outcome.
    // Never infer completion from an accepted, injected or interrupted turn.
    fn observer_digest(&self, update: &Update, direct: bool, broad: bool) -> Option<Value> {
        if !(direct || broad)
            || self.principal.is_none()
            || self.observer_start? > update.serial
            || !(1..=9_007_199_254_740_991).contains(&update.serial)
            || update.reason != "message"
        {
            return None;
        }
        let key = update.key.as_deref()?;
        let message = update.message.as_ref()?;
        // The private local_message publisher only admits persisted local
        // sends and replies. Never put bodies, run IDs or history on a roster.
        if message["sessionKey"] != key
            || message["agentId"] != DEFAULT_AGENT_ID
            || message["message"]["role"] != "assistant"
            || !session_ops::local_key(key, DEFAULT_AGENT_ID)
        {
            return None;
        }
        Some(json!({
            "type":"event","event":"session.observer",
            "payload":{"sessionKey":key,"agentId":DEFAULT_AGENT_ID,"revision":update.serial,
                "updatedAt":update.at,"headline":"Local reply ready.","health":"done"}
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(method: &str, params: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "probe".into(),
            method: method.into(),
            params,
        }
    }

    fn signed_observer() -> Streams {
        Streams::for_device(Some(session_feedback::Principal {
            verified_key_id: "f".repeat(64),
            writer: false,
            admin: false,
        }))
    }
    fn toggle(rpc: &RpcDispatcher, stream: &mut Streams, visible: bool) {
        let req = frame("sessions.observer.visibility", json!({"visible":visible}));
        let RpcDispatchOutcome::Handled(answer) =
            rpc.observer_visibility(&req, stream, || Some(()))
        else {
            panic!()
        };
        assert_eq!(answer, json!({"ok":true}));
    }
    fn commit(rpc: &RpcDispatcher, key: &str, role: &str) {
        rpc.sessions.events.publish(
            Some(key.to_owned()),
            "message",
            Some(json!({
                "sessionKey":key,"agentId":"main","sessionId":"not-status-info",
                "messageId":"private-run","message":{"role":role,"content":"private document"}
            })),
        );
    }
    #[test]
    fn observer_visibility_requires_an_active_signed_connection_and_boolean() {
        let rpc = RpcDispatcher::new();
        let method = "sessions.observer.visibility";
        let req = frame(method, json!({"visible":true}));
        let mut stream = signed_observer();
        toggle(&rpc, &mut stream, true);
        let start = stream.observer_start;
        let RpcDispatchOutcome::Handled(output) =
            rpc.observer_visibility(&req, &mut stream, || Some(()))
        else {
            panic!()
        };
        println!("observer-visible-contract:{}", json!([output]));
        assert!(start.is_some());
        let absent = frame(method, json!({"visible":false}));
        assert!(matches!(
            rpc.observer_visibility(&absent, &mut stream, || None::<()>),
            RpcDispatchOutcome::Error { .. }
        ));
        assert_eq!(stream.observer_start, start);
        let mut unsigned = Streams::default();
        assert!(matches!(
            rpc.observer_visibility(&req, &mut unsigned, || Some(())),
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(unsigned.observer_start.is_none());
        for params in [
            Value::Null,
            json!({}),
            json!({"visible":"false"}),
            json!({"visible":0}),
            json!({"visible":null}),
            json!({"visible":false,"sessionKey":"main"}),
            json!({"visible":false,"connId":"other"}),
            json!([true]),
        ] {
            assert!(matches!(
                rpc.observer_visibility(&frame(method, params), &mut stream, || Some(())),
                RpcDispatchOutcome::Error { .. }
            ));
            assert_eq!(stream.observer_start, start);
        }
    }
    #[tokio::test]
    async fn observer_display_filters_backlog_and_only_describes_a_committed_reply() {
        let rpc = RpcDispatcher::new();
        let mut visible = signed_observer();
        let mut hidden = signed_observer();
        let key = "agent:main:main";
        let watch = frame("sessions.messages.subscribe", json!({"key":"main"}));
        for stream in [&mut visible, &mut hidden] {
            assert!(matches!(
                rpc.handle_subscription(&watch, Some(stream)).await,
                RpcDispatchOutcome::Handled(_)
            ));
        }
        // A queued reply received while hidden cannot later reappear as status.
        commit(&rpc, key, "assistant");
        toggle(&rpc, &mut visible, true);
        assert_eq!(visible.next().await.unwrap().len(), 1);
        assert_eq!(hidden.next().await.unwrap().len(), 1);
        commit(&rpc, key, "user");
        assert_eq!(visible.next().await.unwrap().len(), 1);
        assert_eq!(hidden.next().await.unwrap().len(), 1);
        commit(&rpc, key, "assistant");
        toggle(&rpc, &mut visible, true);
        let pair = visible.next().await.unwrap();
        assert_eq!(pair.len(), 2);
        assert_eq!(pair[0]["event"], "session.message");
        let notice = &pair[1];
        assert_eq!(notice["event"], "session.observer");
        assert_eq!(notice["payload"]["health"], "done");
        assert_eq!(notice["payload"]["sessionKey"], key);
        assert!(!notice.to_string().contains("private"));
        assert!(!notice.to_string().contains("not-status-info"));
        assert_eq!(hidden.next().await.unwrap().len(), 1);
        commit(&rpc, key, "assistant");
        toggle(&rpc, &mut visible, false);
        assert_eq!(visible.next().await.unwrap().len(), 1);
        assert!(visible.observer_start.is_none());
        assert!(signed_observer().observer_start.is_none());
    }

    #[tokio::test]
    async fn observer_visibility_is_not_itself_a_subscription() {
        let rpc = RpcDispatcher::new();
        let mut rows = Vec::new();
        let key = "agent:main:main";
        for direct in [false, true] {
            for broad in [false, true] {
                for shown in [false, true] {
                    let mut stream = signed_observer();
                    toggle(&rpc, &mut stream, shown);
                    assert!(stream.receiver.is_none());
                    if direct {
                        let watch = frame(
                            "sessions.messages.subscribe",
                            json!({"key":"main","subscriptionId":"d"}),
                        );
                        assert!(matches!(
                            rpc.handle_subscription(&watch, Some(&mut stream)).await,
                            RpcDispatchOutcome::Handled(_)
                        ));
                    }
                    if broad {
                        let list = frame("sessions.subscribe", json!({}));
                        assert!(matches!(
                            rpc.handle_subscription(&list, Some(&mut stream)).await,
                            RpcDispatchOutcome::Handled(_)
                        ));
                    }
                    commit(&rpc, key, "assistant");
                    let frames = if direct || broad {
                        stream.next().await.unwrap()
                    } else {
                        Vec::new()
                    };
                    let notices: Vec<_> = frames
                        .iter()
                        .filter(|f| f["event"] == "session.observer")
                        .collect();
                    assert_eq!(notices.len(), usize::from(shown && (direct || broad)));
                    assert_eq!(
                        frames.iter().any(|f| f["event"] == "session.message"),
                        direct
                    );
                    assert_eq!(
                        frames.iter().any(|f| f["event"] == "sessions.changed"),
                        broad
                    );
                    if !direct {
                        assert!(!json!(frames).to_string().contains("private"));
                    }
                    rows.push(json!({"direct":direct,"broad":broad,"shown":shown,"status":notices.first().map(|f|&f["payload"])}));
                }
            }
        }
        let digests: Vec<_> = rows
            .iter()
            .map(|r| &r["status"])
            .filter(|r| !r.is_null())
            .collect();
        assert_eq!(digests.len(), 3);
        println!("observer-digest-contract:{}", json!(digests));
        println!("LOCAL_OBSERVER_AUDIENCE={}", json!(rows));
    }

    #[tokio::test]
    async fn branch_notices_target_the_correct_session_and_keep_reset_semantics() {
        let rpc = RpcDispatcher::new();
        let mut stream = Streams::default();
        let req = frame(
            "sessions.subscribe",
            json!({"rowMode":"sidebar","limit":10}),
        );
        assert!(matches!(
            rpc.handle_subscription(&req, Some(&mut stream)).await,
            RpcDispatchOutcome::Handled(_)
        ));
        let source = "agent:main:main";
        let target = "agent:main:session:forked-chat";
        let mut cases = Vec::new();
        for (method, reason, key, reset) in [
            ("sessions.create", "new", target, false),
            ("sessions.fork", "fork", target, false),
            ("sessions.rewind", "rewind", source, true),
            ("sessions.branches.switch", "branch-switch", source, true),
        ] {
            let response = if reset {
                json!({"editorText":"private text"})
            } else {
                json!({"sessionKey":target,"editorText":"private text"})
            };
            rpc.invalidate_subscription_rows(
                &frame(method, json!({"sessionKey":source})),
                &response,
            );
            let notices = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(notices.len(), 1);
            let event = &notices[0];
            assert_eq!(event["event"], "sessions.changed");
            let body = &event["payload"];
            assert_eq!(body["sessionKey"], key);
            assert_eq!(body["reason"], reason);
            assert_eq!(
                body.get("historyReset"),
                reset.then_some(&Value::Bool(true))
            );
            assert!(!body.to_string().contains("private text"));
            if reason != "new" {
                cases.push(json!([method, body["sessionKey"], body["reason"]]));
            }
        }
        println!("branch-event-fixture:{}", json!(cases));
    }

    #[tokio::test]
    async fn missing_compaction_is_not_a_success_or_an_implicit_creation() {
        let rpc = RpcDispatcher::new();
        let key = "agent:main:session:no-such-trim";
        let req = frame("sessions.compact", json!({"key":key,"maxLines":1}));
        assert!(matches!(
            rpc.handle_request(&req).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        assert!(rpc.sessions.get(key).await.is_none());
    }

    #[tokio::test]
    async fn only_committed_trims_and_deletes_publish_row_invalidations() {
        let rpc = RpcDispatcher::new();
        let mut stream = Streams::default();
        let req = frame(
            "sessions.subscribe",
            json!({"rowMode":"sidebar","limit":10}),
        );
        assert!(matches!(
            rpc.handle_subscription(&req, Some(&mut stream)).await,
            RpcDispatchOutcome::Handled(_)
        ));
        let key = "agent:main:session:trim-test";
        let mut rows = Vec::new();
        for (method, field) in [
            ("sessions.compact", "compacted"),
            ("sessions.delete", "deleted"),
        ] {
            for applied in [false, true] {
                let req = frame(method, json!({"key":key,"maxLines":1}));
                let answer =
                    json!({"ok":true,"key":key, (field):applied,"archived":["private-archive"]});
                rpc.invalidate_subscription_rows(&req, &answer);
                // A FIFO fence distinguishes absence from a test timing out.
                rpc.sessions.events.changed("probe", None);
                let mut actual = Vec::new();
                loop {
                    let events =
                        tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                            .await
                            .unwrap()
                            .unwrap();
                    assert_eq!(events.len(), 1);
                    assert_eq!(events[0]["event"], "sessions.changed");
                    let body = &events[0]["payload"];
                    if body["reason"] == "probe" {
                        break;
                    }
                    assert_eq!(
                        body.get("historyReset"),
                        body.get("sessionKey").map(|_| &Value::Bool(true))
                    );
                    assert!(!body.to_string().contains("private-archive"));
                    actual.push(json!([
                        body["sessionKey"],
                        body["reason"],
                        body["compacted"]
                    ]));
                }
                let expected = match (method, applied) {
                    (_, false) => json!([]),
                    ("sessions.compact", true) => json!([[key, "compact", true]]),
                    _ => json!([[key, "delete", null], [null, "delete", null]]),
                };
                assert_eq!(json!(actual), expected);
                rows.push(json!([method, applied, actual]));
            }
        }
        println!("trim-event-fixture:{}", json!(rows));
    }

    #[tokio::test]
    async fn isolated_targets_unsubscribe_and_no_delayed_replay() {
        let rpc = RpcDispatcher::new();
        let mut view = Streams::default();
        let mut list = Streams::default();
        let req = frame(
            "sessions.messages.subscribe",
            json!({"key":"main","subscriptionId":"browser","initialHistory":{"limit":3}}),
        );
        let RpcDispatchOutcome::Handled(start) =
            rpc.handle_subscription(&req, Some(&mut view)).await
        else {
            panic!()
        };
        assert_eq!(start["initialHistory"]["ok"], true);
        let req_list = frame(
            "sessions.subscribe",
            json!({"rowMode":"sidebar","limit":10}),
        );
        let RpcDispatchOutcome::Handled(ack) =
            rpc.handle_subscription(&req_list, Some(&mut list)).await
        else {
            panic!()
        };
        assert!(ack["list"]["sessions"].is_array());
        let key = "agent:main:main";
        let publish = |k: &str, id: &str| {
            rpc.sessions.events.publish(
                Some(k.to_owned()),
                "message",
                Some(json!({
                    "messageId":id,"message":{"content":"private text"}
                })),
            )
        };
        publish("agent:main:session:other", "foreign");
        publish(key, "first");
        assert_eq!(
            view.next().await.unwrap()[0]["payload"]["messageId"],
            "first"
        );
        let notifications = list.next().await.unwrap();
        assert_eq!(notifications[0]["event"], "sessions.changed");
        assert!(!json!(notifications).to_string().contains("private text"));
        let uninstall = frame("sessions.messages.unsubscribe", req.params.clone());
        assert!(matches!(
            rpc.handle_subscription(&uninstall, Some(&mut view)).await,
            RpcDispatchOutcome::Error { .. }
        ));
        let request = frame(
            "sessions.messages.unsubscribe",
            json!({"key":"main","subscriptionId":"browser"}),
        );
        assert!(matches!(
            rpc.handle_subscription(&request, Some(&mut view)).await,
            RpcDispatchOutcome::Handled(_)
        ));
        publish(key, "while absent");
        rpc.handle_subscription(&req, Some(&mut view)).await;
        publish(key, "fresh");
        assert_eq!(
            view.next().await.unwrap()[0]["payload"]["messageId"],
            "fresh"
        );
        rpc.sessions.events.changed("store", None);
        assert!(view.next().await.is_err());
    }

    #[tokio::test]
    async fn reject_approvals_cross_agent_include_bodies_and_oversubscription() {
        let rpc = RpcDispatcher::new();
        let mut stream = Streams::default();
        for params in [
            json!({"key":"main","includeApprovals":true}),
            json!({"key":"main","includeLiveToolOutput":true}),
            json!({"key":"main","subscriptionId":""}),
            json!({"key":"main","agentId":"another"}),
            json!({"key":"agent:other:main"}),
            json!({"key":"main","initialHistory":{"sessionKey":"other"}}),
        ] {
            let req = frame("sessions.messages.subscribe", params);
            assert!(matches!(
                rpc.handle_subscription(&req, Some(&mut stream)).await,
                RpcDispatchOutcome::Error { .. }
            ));
            assert!(stream.receiver.is_none());
        }
        let req = frame("sessions.subscribe", json!({"includeMessageBodies":true}));
        assert!(matches!(
            rpc.handle_subscription(&req, Some(&mut stream)).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            rpc.handle_request(&req).await,
            RpcDispatchOutcome::Error { .. }
        ));
        for i in 0..=SUBSCRIPTIONS {
            let req = frame(
                "sessions.messages.subscribe",
                json!({"key":"main","subscriptionId":i.to_string()}),
            );
            let outcome = rpc.handle_subscription(&req, Some(&mut stream)).await;
            assert_eq!(
                i < SUBSCRIPTIONS,
                matches!(outcome, RpcDispatchOutcome::Handled(_))
            );
        }
        for _ in 0..=CAPACITY {
            rpc.sessions
                .events
                .changed("reset", Some("agent:main:main"));
        }
        assert!(stream.next().await.is_err());
    }
}
