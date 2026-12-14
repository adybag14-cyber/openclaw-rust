//! Read-only configuration projections for signed, single-owner clients.
//! No provider is initialized. Storage display targets can contain a path
//! or host name; speech options can contain private credentials.
use super::*;
use serde::Deserialize;

const MAX_LOCATIONS: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("invalid catalog request")
}
fn unavailable() -> RpcDispatchOutcome {
    RpcDispatchOutcome::internal_error("local catalog not available")
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        normalize(name).as_str(),
        "storage.locations.list" | "tts.personas"
    )
}

fn valid_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.as_bytes()[0] != b'-'
        && s.bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
}

pub(super) fn project(method: &str, cfg: &Value) -> Option<Value> {
    if cfg.pointer("/agents/ownership").is_some()
        || cfg.pointer("/gateway/roles/definitions").is_some()
    {
        return None;
    }
    match normalize(method).as_str() {
        "storage.locations.list" => describe_storage(cfg),
        "tts.personas" => speech_personas::configured(cfg),
        _ => None,
    }
}

fn describe_storage(cfg: &Value) -> Option<Value> {
    let Some(storage) = cfg.get("storage") else {
        return Some(json!({"locations":[]}));
    };
    let storage = storage.as_object()?;
    let Some(locations) = storage.get("locations") else {
        return Some(json!({"locations":[]}));
    };
    let locations = locations.as_object()?;
    if locations.len() > MAX_LOCATIONS {
        return None;
    }
    let mut names: Vec<_> = locations.keys().collect();
    names.sort_unstable();
    let mut result = Vec::with_capacity(names.len());
    for name in names {
        if !valid_label(name) {
            return None;
        }
        let location = locations.get(name)?.as_object()?;
        let provider = location.get("provider")?.as_str()?;
        if !valid_label(provider) || location.len() != 3 || !location.get("settings")?.is_object() {
            return None;
        }
        // Report configuration intent, never the presence of a usable key.
        // Do not resolve any secret, path or provider-owned setting.
        let encrypted = match location.get("encryption")? {
            Value::String(s) if s == "none" => false,
            Value::Object(m) if m.len() == 1 && m.contains_key("passphrase") => {
                match m.get("passphrase")? {
                    Value::String(s) if !s.trim().is_empty() => true,
                    Value::Object(r) if !r.is_empty() => true,
                    _ => return None,
                }
            }
            _ => return None,
        };
        result.push(json!({"name":name,"provider":provider,"encrypted":encrypted}));
    }
    Some(json!({"locations":result}))
}

impl RpcDispatcher {
    pub(crate) async fn catalog_read<T>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        authority: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        if !handles(&req.method) || session_ops::parse::<Empty>(req).is_err() {
            return invalid();
        }
        if !principal.is_some_and(|p| {
            p.verified_key_id.len() == 64
                && p.verified_key_id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        }) {
            return unavailable();
        }
        let config = self.config.state.lock().await;
        let Some(mut result) = project(&req.method, &config.config) else {
            return unavailable();
        };
        if normalize(&req.method) == "tts.personas" {
            self.tts.state.lock().await.persona.project(&mut result);
        }
        let Some(_authority) = authority() else {
            return unavailable();
        };
        RpcDispatchOutcome::Handled(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locations() -> Value {
        json!({"storage":{"locations":{
            "z-private":{
                "provider":"filesystem",
                "settings":{"path":"do-not-open","other":"setting-never-returned"},
                "encryption":"none"
            },
            "a-demo":{
                "provider":"offline-fixture",
                "settings":{"scope":"private-test"},
                "encryption":{"passphrase":{"redacted":"already-private"}}
            }
        }}})
    }
    #[test]
    fn lists_sorted_policies_without_settings_paths_or_provider_access() {
        let cfg = locations();
        let output = project("storage.locations.list", &cfg).unwrap();
        assert_eq!(
            output,
            json!({"locations":[
                {"name":"a-demo","provider":"offline-fixture","encrypted":true},
                {"name":"z-private","provider":"filesystem","encrypted":false}
            ]})
        );
        for private in [
            "scope",
            "settings",
            "path",
            "setting-never-returned",
            "displayTarget",
            "passphrase",
            "redacted",
            "do-not-open",
        ] {
            assert!(!output.to_string().contains(private));
        }
        for cfg in [
            json!({}),
            json!({"storage":{}}),
            json!({"storage":{"locations":{}}}),
        ] {
            assert_eq!(
                project("storage.locations.list", &cfg),
                Some(json!({"locations":[]}))
            );
        }
        println!("storage-metadata-example:{}", json!({"response":output}));
    }
    #[test]
    fn no_partial_or_ambiguous_listing() {
        for (pointer, value) in [
            ("/storage", json!(21)),
            ("/storage/locations", json!([])),
            ("/storage/locations/z-private/encryption", json!({})),
            ("/storage/locations/z-private/encryption", json!(true)),
            (
                "/storage/locations/z-private/provider",
                json!("other/private"),
            ),
            (
                "/storage/locations/z-private/provider",
                json!("  filesystem"),
            ),
            ("/storage/locations/z-private/settings", json!(null)),
        ] {
            let mut cfg = locations();
            *cfg.pointer_mut(pointer).unwrap() = value;
            assert!(project("storage.locations.list", &cfg).is_none());
        }
        for id in [
            "",
            "-source",
            "private@example.test",
            "A_TEST",
            "shared/path",
            "bad\nname",
        ] {
            assert!(!valid_label(id));
        }
        assert!(valid_label(&"a".repeat(63)));
        assert!(!valid_label(&"a".repeat(64)));
        let mut cfg = locations();
        cfg["agents"] = json!({"ownership":{}});
        assert_eq!(project("storage.locations.list", &cfg), None);
        let mut cfg = locations();
        cfg["gateway"] = json!({"roles":{"definitions":{}}});
        assert_eq!(project("storage.locations.list", &cfg), None);
        let many = (0..=MAX_LOCATIONS)
            .map(|i| {
                (
                    format!("store-{i}"),
                    json!({"provider":"fixture","settings":{},"encryption":"none"}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        assert!(project(
            "storage.locations.list",
            &json!({"storage":{"locations":many}})
        )
        .is_none());
    }

    async fn read(
        rpc: &RpcDispatcher,
        key: Option<&str>,
        permit: bool,
        params: Value,
    ) -> RpcDispatchOutcome {
        let principal = key.map(|s| session_feedback::Principal {
            verified_key_id: s.repeat(64),
            admin: false,
            writer: false,
        });
        let req = RpcRequestFrame {
            id: "storage".into(),
            method: "storage.locations.list".into(),
            params,
        };
        rpc.catalog_read(&req, principal.as_ref(), || permit.then_some(()))
            .await
    }

    #[tokio::test]
    async fn follows_guarded_config_updates_without_activating_a_backend() {
        let rpc = RpcDispatcher::new();
        let snapshot = rpc.config.get_snapshot().await;
        assert!(config_store_path_is_memory(&snapshot.path));
        assert!(
            matches!(read(&rpc,Some("a"),true,json!({})).await,RpcDispatchOutcome::Handled(v) if v==json!({"locations":[]}))
        );
        let cfg = locations();
        let committed = rpc
            .config
            .patch(cfg.to_string(), Some(snapshot.hash.clone()))
            .await
            .unwrap();
        assert_ne!(committed.hash, snapshot.hash);
        let expected = project("storage.locations.list", &cfg).unwrap();
        assert!(
            matches!(read(&rpc,Some("a"),true,json!({})).await,RpcDispatchOutcome::Handled(v) if v==expected)
        );
        assert!(rpc
            .config
            .patch(json!({"storage":null}).to_string(), Some(snapshot.hash))
            .await
            .is_err());
        assert!(
            matches!(read(&rpc,Some("a"),true,json!({})).await,RpcDispatchOutcome::Handled(v) if v==expected)
        );
        rpc.config
            .patch(json!({"storage":null}).to_string(), Some(committed.hash))
            .await
            .unwrap();
        assert!(
            matches!(read(&rpc,Some("a"),true,json!({})).await,RpcDispatchOutcome::Handled(v) if v==json!({"locations":[]}))
        );
    }

    #[tokio::test]
    async fn only_an_authorized_reader_sees_public_speech_metadata() {
        let rpc = RpcDispatcher::new();
        let snapshot = rpc.config.get_snapshot().await;
        assert!(config_store_path_is_memory(&snapshot.path));
        let entry = json!({"tts":{"persona":"talker","personas":{"talker":{
            "description":"Local sample","provider":"edge",
            "providers":{"edge":{"speaker":"PRIVATE_FIXTURE"}}
        }}}});
        let principal = session_feedback::Principal {
            verified_key_id: "a".repeat(64),
            admin: false,
            writer: false,
        };
        let mut req = RpcRequestFrame {
            id: "voice".into(),
            method: "tts.personas".into(),
            params: json!({}),
        };
        rpc.config
            .patch(entry.to_string(), Some(snapshot.hash))
            .await
            .unwrap();
        let outcome = rpc.catalog_read(&req, Some(&principal), || Some(())).await;
        let expected = json!({"active":"talker","personas":[{
            "id":"talker","description":"Local sample","provider":"microsoft","providers":["microsoft"]
        }]});
        assert!(matches!(outcome,RpcDispatchOutcome::Handled(v) if v==expected));
        assert!(matches!(
            rpc.handle_request(&req).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            rpc.catalog_read(&req, None, || Some(())).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            rpc.catalog_read(&req, Some(&principal), || None::<()>)
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
        req.params = json!({"provider":"invalid"});
        assert!(matches!(
            rpc.catalog_read(&req, Some(&principal), || Some(())).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        for mut cfg in [
            json!({"agents":{"ownership":{}}}),
            json!({"gateway":{"roles":{"definitions":{}}}}),
        ] {
            cfg["tts"] = entry["tts"].clone();
            assert!(project("tts.personas", &cfg).is_none());
        }
        assert_eq!(project("tts.convert", &entry), None);
    }

    #[tokio::test]
    async fn requires_live_authority_and_closed_parameters() {
        let rpc = RpcDispatcher::new();
        for (key, permit) in [(None, true), (Some("X"), true), (Some("b"), false)] {
            assert!(matches!(
                read(&rpc, key, permit, json!({})).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        for params in [
            json!({"name":"demo"}),
            json!({"all":true}),
            json!({"probe":true}),
            json!([]),
        ] {
            assert!(matches!(
                read(&rpc, Some("a"), true, params).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        let req = RpcRequestFrame {
            id: "storage".into(),
            method: "storage.locations.list".into(),
            params: json!({}),
        };
        assert!(matches!(
            rpc.handle_request(&req).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
    }
}
