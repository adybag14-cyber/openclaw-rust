//! A local gateway process has one in-memory TTS preferences record. Only
//! the ID changes: never the config, provider, voice, secrets or auto mode.
//! It is not applied to audio synthesis by this compatibility surface.
use super::*;

#[derive(Debug, Clone)]
pub(super) enum Preference {
    // Distinguish a fresh preference record from a user explicitly choosing
    // no persona, even when the configuration sets a default.
    Inherit,
    Off,
    Chosen(String),
}

pub(crate) fn handles(method: &str) -> bool {
    normalize(method) == "tts.setpersona"
}

fn contains(catalog: &Value, id: &str) -> bool {
    catalog
        .get("personas")
        .and_then(Value::as_array)
        .is_some_and(|profiles| profiles.iter().any(|item| item["id"].as_str() == Some(id)))
}

impl Preference {
    pub(super) fn project(&self, catalog: &mut Value) {
        let id = match self {
            Self::Inherit => return,
            Self::Off => None,
            Self::Chosen(id) => Some(id).filter(|id| contains(catalog, id)),
        };
        catalog["active"] = json!(id);
    }

    fn select(params: &Value, catalog: &Value) -> Option<Self> {
        let map = params.as_object()?;
        if map.len() != 1 {
            return None;
        }
        let input = map.get("persona")?;
        if input.is_null() {
            return Some(Self::Off);
        }
        let input = input.as_str()?;
        if input.len() > 1024 {
            return None;
        }
        // Match JavaScript trim(), including BOM but excluding NEXT LINE.
        let id = input
            .trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
            .to_ascii_lowercase();
        match id.as_str() {
            "" | "none" | "off" | "default" => Some(Self::Off),
            _ if contains(catalog, &id) => Some(Self::Chosen(id)),
            _ => None,
        }
    }
}

impl RpcDispatcher {
    pub(crate) async fn speech_choice<T>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        authority: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        let unavailable =
            || RpcDispatchOutcome::internal_error("local voice preference unavailable");
        if !handles(&req.method)
            || !principal
                .is_some_and(|p| (p.writer || p.admin) && tool_usage::hex64(&p.verified_key_id))
        {
            return unavailable();
        }
        // Readers and writers take these two locks in that order. Do not
        // hold a live-settings guard over an await.
        let cfg = self.config.state.lock().await;
        let Some(catalog) = catalog_reads::project("tts.personas", &cfg.config) else {
            return unavailable();
        };
        let Some(next) = Preference::select(&req.params, &catalog) else {
            return RpcDispatchOutcome::bad_request(
                "invalid TTS persona; use a configured id or null",
            );
        };
        let mut state = self.tts.state.lock().await;
        let Some(_current) = authority() else {
            return unavailable();
        };
        let value = match &next {
            Preference::Chosen(id) => json!(id),
            _ => Value::Null,
        };
        state.persona = next;
        state.updated_at_ms = now_ms();
        RpcDispatchOutcome::Handled(json!({"persona":value}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(method: &str, params: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "speech".into(),
            method: method.into(),
            params,
        }
    }

    fn actor() -> session_feedback::Principal {
        session_feedback::Principal {
            verified_key_id: "b".repeat(64),
            admin: false,
            writer: true,
        }
    }

    async fn fixture() -> RpcDispatcher {
        let rpc = RpcDispatcher::new();
        let snap = rpc.config.get_snapshot().await;
        assert!(config_store_path_is_memory(&snap.path));
        let cfg = json!({"tts":{"persona":"narrator","personas":{
           "narrator":{"label":"Default label"},
           "guest-2":{"label":"Reader","providers":{"edge":{"speaker":"HIDDEN_SETTINGS"}}}
        }}});
        rpc.config
            .patch(cfg.to_string(), Some(snap.hash))
            .await
            .unwrap();
        rpc
    }

    async fn active(rpc: &RpcDispatcher) -> Value {
        let req = frame("tts.personas", json!({}));
        let mut reader = actor();
        reader.writer = false;
        let RpcDispatchOutcome::Handled(result) =
            rpc.catalog_read(&req, Some(&reader), || Some(())).await
        else {
            panic!("signed single-owner reader")
        };
        assert!(!result.to_string().contains("HIDDEN_SETTINGS"));
        result.get("active").unwrap().clone()
    }

    #[tokio::test]
    async fn selection_and_explicit_clear_follow_configured_id_not_a_label_or_provider() {
        let rpc = fixture().await;
        let before = rpc.config.get_snapshot().await;
        let original = rpc.tts.snapshot().await;
        let actor = actor();
        let mut samples = vec![];
        let mut expected = json!("narrator");
        assert_eq!(active(&rpc).await, expected);
        for (selector, ok) in [
            (json!("  GuEsT-2 "), true),
            (json!("Reader"), false),
            (json!("missing"), false),
            (json!("  DeFaULT"), true),
            (json!("narrator"), true),
            (json!("NONE"), true),
            (json!("\u{feff}GuEsT-2"), true),
            (json!("\u{85}guest-2"), false),
            (json!(" OFF "), true),
            (json!("narrator"), true),
            (json!("   "), true),
            (json!("guest-2"), true),
            (Value::Null, true),
        ] {
            let params = json!({"persona":selector});
            let req = frame("tts.setPersona", params.clone());
            let reply = match rpc.speech_choice(&req, Some(&actor), || Some(())).await {
                RpcDispatchOutcome::Handled(v) => {
                    assert!(ok);
                    let canonical = selector
                        .as_str()
                        .unwrap_or("")
                        .trim_matches(|c: char| c == ' ' || c == '\u{feff}')
                        .to_ascii_lowercase();
                    expected = match canonical.as_str() {
                        "narrator" | "guest-2" => json!(canonical),
                        _ => Value::Null,
                    };
                    assert_eq!(v, json!({"persona":expected}));
                    v
                }
                RpcDispatchOutcome::Error { code: 400, .. } if !ok => Value::Null,
                _ => panic!("unexpected persona response"),
            };
            let active = active(&rpc).await;
            assert_eq!(active, expected);
            samples.push(json!({"params":params,"reply":reply,"active":active}));
        }
        assert_eq!(before.hash, rpc.config.get_snapshot().await.hash);
        let after = rpc.tts.snapshot().await;
        assert_eq!(
            (original.enabled, original.auto_mode, original.provider),
            (after.enabled, after.auto_mode, after.provider)
        );
        println!("LOCAL_SPEECH_CHOICES={}", json!(samples));
    }

    #[tokio::test]
    async fn a_missing_or_stale_authority_and_invalid_parameters_never_change_the_choice() {
        let rpc = fixture().await;
        let request = frame("tts.setPersona", json!({"persona":null}));
        let actor = actor();
        let reader = session_feedback::Principal {
            writer: false,
            ..self::actor()
        };
        let unverified = session_feedback::Principal {
            verified_key_id: "z".repeat(64),
            ..self::actor()
        };
        for who in [None, Some(&reader), Some(&unverified)] {
            assert!(matches!(
                rpc.speech_choice(&request, who, || Some(())).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert!(matches!(
            rpc.speech_choice(&request, Some(&actor), || None::<()>)
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            rpc.handle_request(&request).await,
            RpcDispatchOutcome::Error { .. }
        ));
        for params in [
            Value::Null,
            json!({}),
            json!([]),
            json!({"persona":1}),
            json!({"persona":[]}),
            json!({"persona":"guest-2","provider":"edge"}),
            json!({"persona":"x".repeat(1025)}),
        ] {
            let req = frame("tts.setPersona", params);
            assert!(matches!(
                rpc.speech_choice(&req, Some(&actor), || Some(())).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        assert_eq!(active(&rpc).await, json!("narrator"));
        let admin = session_feedback::Principal {
            writer: false,
            admin: true,
            ..self::actor()
        };
        assert!(matches!(
            rpc.speech_choice(&request, Some(&admin), || Some(())).await,
            RpcDispatchOutcome::Handled(_)
        ));
        assert_eq!(active(&rpc).await, Value::Null);
        assert_eq!(active(&fixture().await).await, json!("narrator"));
    }

    #[test]
    fn an_id_no_longer_in_the_catalog_is_not_exposed_or_silently_replaced() {
        let mut catalog = json!({"active":"default","personas":[{"id":"default"}]});
        Preference::Chosen("gone".into()).project(&mut catalog);
        assert_eq!(catalog["active"], Value::Null);
        assert!(!catalog.to_string().contains("gone"));
    }
}
