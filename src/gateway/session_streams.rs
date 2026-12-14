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
                at: now_ms(),
            }))
            .is_ok()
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
    receiver: Option<broadcast::Receiver<Arc<Update>>>,
    catalog: Option<u64>,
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
        let Some(reader) = self.receiver.as_mut() else {
            return std::future::pending().await;
        };
        loop {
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
                if matches!(
                    update.reason,
                    "rewind" | "switch" | "delete" | "reset" | "compact"
                ) {
                    meta["historyReset"] = json!(true);
                }
                frames.push(json!({"type":"event","event":"sessions.changed","payload":meta}));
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
                answer["list"] = match self.list_with_pins(&list, pins).await {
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
            "sessions.create" | "sessions.fork" => "new",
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
            "sessions.delete" => "delete",
            "sessions.compact" => "compact",
            "sessions.branches.switch" => "switch",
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
        } else {
            self.sessions.events.changed("update", None);
        }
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
