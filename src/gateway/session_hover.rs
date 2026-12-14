//! Control UI hover cards, restricted to the current single-owner local
//! catalog. No provider, filesystem, plugin or subagent lookup.
use super::*;

pub(crate) fn handles(name: &str) -> bool {
    normalize(name) == "controlui.sessionpreview"
}

fn trim_js(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn parse(value: &Value) -> Option<&str> {
    let record = value.as_object()?;
    if record.len() != 1 {
        return None;
    }
    let key = trim_js(record.get("sessionKey")?.as_str()?);
    (!key.is_empty() && key.encode_utf16().take(513).count() <= 512).then_some(key)
}

// Compare length in UTF-16 units, but return the original scalar slice.
// Do not add an ellipsis, or split an astral character at the boundary.
fn compact(value: &str, limit: usize) -> Option<&str> {
    let text = trim_js(value);
    let mut used = 0;
    for (i, c) in text.char_indices() {
        used += c.len_utf16();
        if used > limit {
            return (i != 0).then_some(&text[..i]);
        }
    }
    (!text.is_empty()).then_some(text)
}

fn card(source: Option<&Value>) -> Value {
    let Some(row) = source else {
        return json!({"status":"unavailable"});
    };
    let mut out = json!({
        "status":"ok", "sessionKey":row["sessionKey"], "agentId":row["agentId"]
    });
    for (field, limit) in [
        ("title", 200),
        ("derivedTitle", 200),
        ("kind", 64),
        ("channel", 80),
        ("lastMessagePreview", 200),
    ] {
        if let Some(value) = row
            .get(field)
            .and_then(Value::as_str)
            .and_then(|v| compact(v, limit))
        {
            out[field] = json!(value);
        }
    }
    if let Some(at) = row.get("updatedAt").filter(|v| v.is_number()) {
        out["updatedAt"] = at.clone();
    }
    if let Some(archived) = row.get("archived").and_then(Value::as_bool) {
        out["archived"] = json!(archived);
    }
    out
}

fn local_row(entry: &SessionEntry, key: &str) -> Option<Value> {
    let descriptor = parse_session_key(key);
    if entry.key != key
        || !session_ops::local_key(key, DEFAULT_AGENT_ID)
        || entry.kind != descriptor.kind
        || entry.channel != descriptor.channel
        || entry.agent_id.as_deref() != Some(DEFAULT_AGENT_ID)
        || entry.spawned_by.is_some()
        || entry.spawn_depth.is_some_and(|n| n > 0)
        || entry.sidebar.snoozed(now_ms())
        || entry.sidebar.archived()
    {
        return None;
    }
    let session = session_ops::project(entry, true, true);
    Some(json!({
        "sessionKey": entry.key,
        "agentId": DEFAULT_AGENT_ID,
        "title": entry.presentation_name.as_deref().or(entry.label.as_deref()),
        "derivedTitle":session["derivedTitle"],
        "kind":session["kind"],
        "channel":entry.channel,
        "updatedAt":entry.updated_at_ms,
        "lastMessagePreview":session["lastMessagePreview"],
        "archived":false
    }))
}

impl RpcDispatcher {
    pub(crate) async fn session_hover<T>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        authority: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        let unavailable = || RpcDispatchOutcome::internal_error("session preview unavailable");
        if !handles(&req.method)
            || !principal.is_some_and(|p| tool_usage::hex64(&p.verified_key_id))
        {
            return unavailable();
        }
        let Some(key) = parse(&req.params) else {
            return RpcDispatchOutcome::bad_request("invalid controlUi.sessionPreview params");
        };
        // Only "main" and exact canonical local chat keys. Never reinterpret
        // another source's alias as a local conversation.
        let key = if key == "main" {
            "agent:main:main"
        } else {
            key
        };
        let config = self.config.state.lock().await;
        if !session_storage::local_only(&config.config) {
            return unavailable();
        }
        let selected = session_runtime_config_from_config(&config.config).store_path;
        let runtime = self.sessions.runtime.lock().await;
        if runtime.store_path != selected.as_deref().unwrap_or(SESSION_STORE_PATH) {
            return unavailable();
        }
        let entries = self.sessions.entries.lock().await;
        let row = entries.get(key).and_then(|entry| local_row(entry, key));
        let result = card(row.as_ref());
        let Some(_authority) = authority() else {
            return unavailable();
        };
        RpcDispatchOutcome::Handled(result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, send};
    use super::*;

    #[test]
    fn projection_is_closed_bounded_and_scalar_safe() {
        let lamp = "\u{1f4a1}";
        let partial = format!(" {}{}more ", "a".repeat(199), lamp);
        let exact = format!("{}{}more", "b".repeat(198), lamp);
        let inputs = [
            Value::Null,
            json!({}),
            json!({"sessionKey":""}),
            json!({"sessionKey":" \n\t"}),
            json!({"sessionKey":72}),
            json!({"sessionKey":"\u{feff}main\u{a0}"}),
            json!({"sessionKey":"\u{85}main"}),
            json!({"sessionKey":lamp.repeat(256)}),
            json!({"sessionKey":format!("{}a",lamp.repeat(256))}),
            json!({"sessionKey":"main","extra":false}),
        ];
        let keys = inputs.map(|input| json!({"input":input,"expected":parse(&input)}));
        assert_eq!(keys[5]["expected"], "main");
        assert_eq!(keys[6]["expected"], "\u{85}main");
        assert_eq!(keys[7]["expected"], lamp.repeat(256));
        for index in [0, 1, 2, 3, 4, 8, 9] {
            assert_eq!(keys[index]["expected"], Value::Null);
        }
        let inputs = [
            Value::Null,
            json!({"sessionKey":"main","agentId":"main","updatedAt":null}),
            json!({"sessionKey":"main","agentId":"main","updatedAt":42,"channel":" chat ",
                   "kind":" direct ","title":" Study ","derivedTitle":"Start ","lastMessagePreview":" End ","archived":false}),
            json!({"sessionKey":"a","agentId":"main","kind":"k".repeat(65),"channel":"x".repeat(81),
                   "title":partial,"derivedTitle":exact,"lastMessagePreview":lamp.repeat(110),"archived":true}),
            json!({"sessionKey":"b","agentId":"main","title":"  ","derivedTitle":"\u{feff}",
                   "lastMessagePreview":"\u{85}","updatedAt":0}),
            json!({"sessionKey":"c","agentId":"main","lastMessagePreview":"line1\nline2",
                   "sessionId":"private-note","anything":"private-note"}),
        ];
        let rows=inputs.map(|source|json!({"source":source, "result":card((!source.is_null()).then_some(&source))}));
        assert_eq!(rows[0]["result"], json!({"status":"unavailable"}));
        assert_eq!(
            rows[1]["result"],
            json!({"status":"ok","sessionKey":"main","agentId":"main"})
        );
        assert_eq!(rows[3]["result"]["title"], "a".repeat(199));
        assert_eq!(
            rows[3]["result"]["derivedTitle"],
            format!("{}{}", "b".repeat(198), lamp)
        );
        assert_eq!(rows[3]["result"]["lastMessagePreview"], lamp.repeat(100));
        assert!(!rows[5]["result"].to_string().contains("private-note"));
        println!("local-hover-fixture:{}", json!({"keys":keys,"rows":rows}));
    }

    fn request(params: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "hover".to_string(),
            method: "controlUi.sessionPreview".into(),
            params,
        }
    }
    fn reader() -> session_feedback::Principal {
        session_feedback::Principal {
            verified_key_id: "5".repeat(64),
            admin: false,
            writer: false,
        }
    }
    #[tokio::test]
    async fn no_legacy_unsigned_or_stale_previews() {
        let rpc = RpcDispatcher::new();
        let signed = reader();
        let malformed = session_feedback::Principal {
            verified_key_id: "bad".into(),
            ..reader()
        };
        let req = request(json!({"sessionKey":"main"}));
        assert!(matches!(
            rpc.handle_request(&req).await,
            RpcDispatchOutcome::Error { .. }
        ));
        for p in [None, Some(&malformed)] {
            assert!(matches!(
                rpc.session_hover(&req, p, || Some(())).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert!(matches!(
            rpc.session_hover(&req, Some(&signed), || None::<()>).await,
            RpcDispatchOutcome::Error { .. }
        ));
        let req = request(json!({"sessionKey":"main","limit":1}));
        assert!(matches!(
            rpc.session_hover(&req, Some(&signed), || Some(())).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
    }

    #[tokio::test]
    async fn preview_uses_one_live_direct_row_and_cannot_disclose_routing_fields() {
        let rpc = RpcDispatcher::new();
        let signed = reader();
        let created = read(
            &rpc,
            "sessions.create",
            json!({"agentId":"main","displayName":"Lunar"}),
        )
        .await;
        let key = created["key"].as_str().unwrap();
        send(&rpc, key, "a", "first message", "chat.send").await;
        send(&rpc, key, "b", "most recent", "agent.assistant").await;
        {
            let mut entries = rpc.sessions.entries.lock().await;
            let entry = entries.get_mut(key).unwrap();
            entry.auth_profile_override = Some("private-note".to_owned());
            entry.last_to = Some("private-note".to_owned());
        }
        let req = request(json!({"sessionKey":key}));
        let RpcDispatchOutcome::Handled(data) =
            rpc.session_hover(&req, Some(&signed), || Some(())).await
        else {
            panic!("preview")
        };
        assert_eq!(data["status"], "ok");
        assert_eq!(data["agentId"], "main");
        assert_eq!(data["sessionKey"], key);
        assert_eq!(data["title"], "Lunar");
        assert_eq!(data["derivedTitle"], "first message");
        assert_eq!(data["lastMessagePreview"], "most recent");
        assert!(!data.to_string().contains("private-note"));
        for field in [
            "sessionId",
            "history",
            "lastTo",
            "pins",
            "goal",
            "authProfileOverride",
        ] {
            assert!(data.get(field).is_none());
        }
        {
            let mut entries = rpc.sessions.entries.lock().await;
            let row = entries.get_mut(key).unwrap();
            let before = row.channel.replace("not-a-local-channel".to_owned());
            assert!(local_row(row, key).is_none());
            row.channel = before;
            let before = std::mem::replace(&mut row.kind, SessionKind::Group);
            assert!(local_row(row, key).is_none());
            row.kind = before;
            assert!(local_row(row, key).is_some());
            row.sidebar.archive(true, now_ms());
            assert!(local_row(row, key).is_none());
            row.sidebar.archive(false, now_ms());
            assert!(local_row(row, key).is_some());
            row.spawned_by = Some("private-note".into());
        }
        for alias in [
            key,
            "agent:private:main",
            "agent:main:cron:private",
            "unregistered",
        ] {
            let request = request(json!({"sessionKey":alias}));
            let observed = rpc
                .session_hover(&request, Some(&signed), || Some(()))
                .await;
            assert!(
                matches!(observed,RpcDispatchOutcome::Handled(v) if v==json!({"status":"unavailable"}))
            );
        }
    }
}
