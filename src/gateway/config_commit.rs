//! Config commits are single-writer transactions. A failed disk write never
//! becomes the live document. Only explicit, trusted local stores are supported.
use super::*;
use std::io::{ErrorKind, Read};

const HIDDEN: &str = "__OPENCLAW_REDACTED__";
const LIMIT: usize = 4 * 1024 * 1024;

fn sensitive_field(name: &str) -> bool {
    let key = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(
        key.as_str(),
        "env"
            | "environment"
            | "auth"
            | "authorization"
            | "credentials"
            | "secrets"
            | "authprofiles"
            | "apikeys"
            | "tokens"
            | "cookie"
            | "cookies"
            | "webhook"
            | "headers"
            | "privatekey"
            | "accesskey"
            | "signingkey"
            | "seed"
            | "mnemonic"
            | "passphrase"
            | "password"
            | "passwd"
            | "privatekeypem"
            | "proxy"
            | "key"
            | "pem"
            | "webhooks"
    ) || [
        "apikey",
        "password",
        "passwd",
        "authkey",
        "token",
        "secret",
        "secrets",
        "privatekey",
        "credentials",
        "headers",
        "authorization",
        "cookie",
        "webhookurl",
        "passphrase",
        "signingkey",
        "accesstoken",
        "connectionstring",
        "bearer",
    ]
    .iter()
    .any(|s| key.ends_with(s))
}

fn hide_value(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        let s = s.trim();
        s.starts_with("-----BEGIN ")
            || s.to_ascii_lowercase().starts_with("bearer ")
            || (s.contains("://") && (s.contains('@') || s.contains('?') || s.contains('#')))
    })
}

fn redact(value: &Value) -> Value {
    if hide_value(value) {
        return json!(HIDDEN);
    }
    match value {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let output = if !v.is_null() && sensitive_field(k) {
                        json!(HIDDEN)
                    } else {
                        redact(v)
                    };
                    (k.clone(), output)
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(redact).collect()),
        _ => value.clone(),
    }
}

fn contains_hidden(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.values().any(contains_hidden),
        Value::Array(a) => a.iter().any(contains_hidden),
        _ => v.as_str() == Some(HIDDEN),
    }
}

// Restore only a redacted predecessor at the same location. Never treat a
// moved array element, new field, or new store as permission to copy a secret.
fn restore(value: &mut Value, previous: Option<&Value>, key: &str) -> Result<(), String> {
    let invalid = "invalid or misplaced redacted field; reload config and retry";
    if value.as_str() == Some(HIDDEN) {
        let old = previous
            .filter(|old| !old.is_null() && (sensitive_field(key) || hide_value(old)))
            .ok_or(invalid)?;
        *value = old.clone();
    } else if let Value::Object(m) = value {
        for (name, item) in m {
            restore(item, previous.and_then(|old| old.get(name)), name)?;
        }
    } else if value.is_array() && contains_hidden(value) {
        let old = previous.ok_or(invalid)?;
        if redact(old) != *value {
            return Err(invalid.into());
        }
        *value = old.clone();
    }
    Ok(())
}

fn selected_path(config: &Value) -> Result<String, String> {
    let mut chosen = None;
    for (section, names) in [
        (
            "config",
            &["storePath", "store_path", "statePath", "state_path"][..],
        ),
        ("runtime", &["configStorePath", "config_store_path"][..]),
    ] {
        let Some(obj) = config.get(section).and_then(Value::as_object) else {
            continue;
        };
        for name in names {
            let Some(v) = obj.get(*name) else { continue };
            let path = v
                .as_str()
                .filter(|p| {
                    !p.is_empty()
                        && p.trim() == *p
                        && p.len() <= 2048
                        && !p.chars().any(char::is_control)
                })
                .ok_or("invalid config store path")?;
            if chosen.is_some_and(|prior| prior != path) {
                return Err("ambiguous config store path".into());
            }
            chosen = Some(path);
        }
    }
    Ok(chosen.unwrap_or(CONFIG_STORE_PATH).to_owned())
}

pub(super) fn safe_local_path(path: &Path) -> bool {
    use std::path::Component;
    if !path.is_absolute()
        || path
            .components()
            .any(|p| matches!(p, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        {
            return false;
        }
        if path
            .components()
            .any(|p| matches!(p,Component::Normal(name) if name.to_string_lossy().contains(':')))
        {
            return false;
        }
    }
    for item in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match std::fs::symlink_metadata(item) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return false;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return false;
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return false,
        }
    }
    true
}

fn read_store(path: &str) -> Result<Option<ConfigStoreDiskState>, String> {
    if config_store_path_is_memory(path) {
        return Ok(None);
    }
    let file = Path::new(path);
    if !safe_local_path(file) || file.file_name().is_none() {
        return Err("expected a local absolute config file without links".into());
    }
    let meta = match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= LIMIT as u64 => meta,
        _ => return Err("expected a regular config store no larger than 4 MiB".into()),
    };
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(file)
        .and_then(|f| f.take(LIMIT as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "unreadable config store")?;
    if bytes.len() > LIMIT {
        return Err("config store too large".into());
    }
    let envelope: ConfigStoreDiskState =
        serde_json::from_slice(&bytes).map_err(|_| "malformed or unrelated config store")?;
    if !envelope.config.is_object()
        || selected_path(&envelope.config)? != path
        || contains_hidden(&envelope.config)
    {
        return Err("malformed or redirected config store".into());
    }
    Ok(Some(envelope))
}

fn revision() -> Result<String, String> {
    // The client must never receive an unkeyed digest of low-entropy
    // credentials. This token is deliberately scoped to one live revision.
    let mut entropy = [0u8; 32];
    getrandom::getrandom(&mut entropy).map_err(|_| "config revision unavailable")?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(entropy))
}

fn result(state: &ConfigState) -> ConfigUpdateResult {
    ConfigUpdateResult {
        path: state.path.clone(),
        config: redact(&state.config),
        hash: state.hash.clone(),
    }
}

impl ConfigRegistry {
    pub(super) async fn set(
        &self,
        raw: String,
        base_hash: Option<String>,
    ) -> Result<ConfigUpdateResult, String> {
        self.update(parse_config_raw(raw, "config.set")?, base_hash, false)
            .await
    }

    pub(super) async fn patch(
        &self,
        raw: String,
        base_hash: Option<String>,
    ) -> Result<ConfigUpdateResult, String> {
        self.update(parse_config_raw(raw, "config.patch")?, base_hash, true)
            .await
    }

    async fn update(
        &self,
        mut change: Value,
        base_hash: Option<String>,
        patch: bool,
    ) -> Result<ConfigUpdateResult, String> {
        let mut guard = self.state.clone().lock_owned().await;
        require_base_hash(base_hash, &guard)?;
        tokio::task::spawn_blocking(move || {
            let has_sentinel = contains_hidden(&change);
            if has_sentinel {
                restore(&mut change, Some(&guard.config), "")?;
            }
            let mut proposed = if patch {
                apply_merge_patch(guard.config.clone(), change.clone())
            } else {
                change.clone()
            };
            let path = selected_path(&proposed)?;
            let switched = path != guard.path;
            if switched && has_sentinel {
                return Err("redacted fields cannot be moved between stores".to_owned());
            }
            let disk = read_store(&path)?;
            if switched && patch {
                // A patch on an explicit different store targets *its* state,
                // not the credentials or unrelated values in the active store.
                let base = disk
                    .map(|state| state.config)
                    .unwrap_or_else(default_gateway_config_document);
                proposed = apply_merge_patch(base, change);
                if selected_path(&proposed)? != path {
                    return Err("config store switch would redirect".into());
                }
            } else if switched && disk.is_some() {
                return Err("open existing store with config.patch before replacing it".into());
            } else if !switched
                && !config_store_path_is_memory(&path)
                && !disk.is_some_and(|saved| {
                    saved.config == guard.config && saved.updated_at_ms == guard.updated_at_ms
                })
            {
                return Err("config store changed externally; reload before saving".into());
            }
            let next = ConfigState {
                path,
                config: proposed,
                hash: revision()?,
                updated_at_ms: now_ms(),
            };
            if !config_store_path_is_memory(&next.path) {
                let bytes = serde_json::to_vec_pretty(&ConfigStoreDiskState {
                    config: next.config.clone(),
                    updated_at_ms: next.updated_at_ms,
                })
                .map_err(|_| "failed serializing config store")?;
                if bytes.len() > LIMIT {
                    return Err("config store too large".into());
                }
                crate::atomic_snapshot::replace(Path::new(&next.path), &bytes)
                    .map_err(|_| "failed committing config store")?;
            }
            *guard = next;
            Ok(result(&guard))
        })
        .await
        .map_err(|_| "config worker unavailable")?
    }

    pub(super) async fn reload_from_store(&self) -> Result<ConfigUpdateResult, String> {
        let mut guard = self.state.clone().lock_owned().await;
        if config_store_path_is_memory(&guard.path) {
            return Ok(result(&guard));
        }
        tokio::task::spawn_blocking(move || {
            let saved = read_store(&guard.path)?.ok_or("config store missing")?;
            *guard = ConfigState {
                path: guard.path.clone(),
                config: saved.config,
                hash: revision()?,
                updated_at_ms: saved.updated_at_ms,
            };
            Ok(result(&guard))
        })
        .await
        .map_err(|_| "config worker unavailable")?
    }
}

fn public_config(config: &Value) -> Value {
    let mut projected = json!({});
    for (section, fields) in [
        ("session", &["mainKey", "scope"][..]),
        ("ui", &["seamColor"][..]),
        ("tts", &["maxTextLength"][..]),
    ] {
        for name in fields {
            if let Some(v) = config
                .get(section)
                .and_then(|o| o.get(*name))
                .filter(|v| v.is_number() || v.is_string())
            {
                projected[section][*name] = redact(v);
            }
        }
    }
    projected
}

impl RpcDispatcher {
    pub(crate) async fn config_view(
        &self,
        req: &RpcRequestFrame,
        admin: bool,
    ) -> RpcDispatchOutcome {
        if !req
            .params
            .as_object()
            .is_some_and(|params| params.is_empty())
        {
            return RpcDispatchOutcome::bad_request("config.get expects an empty object");
        }
        let snapshot = self.config.get_snapshot().await;
        let config = if admin {
            redact(&snapshot.config)
        } else {
            public_config(&snapshot.config)
        };
        let raw = admin.then(|| serde_json::to_string_pretty(&config).unwrap_or_default());
        RpcDispatchOutcome::Handled(json!({
            "exists":true,"valid":true,"path":admin.then_some(snapshot.path),
            "raw":raw,"parsed":admin.then_some(&config),"config":config,
            "sourceConfig":config,"resolved":config,"runtimeConfig":config,
            "hash":snapshot.hash,"updatedAtMs":snapshot.updated_at_ms,
            "issues":[],"warnings":[],"legacyIssues":[]
        }))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("cfg-{}", revision().unwrap()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        (root, path)
    }

    async fn patch(r: &ConfigRegistry, v: Value) -> Result<ConfigUpdateResult, String> {
        r.patch(v.to_string(), Some(r.get_snapshot().await.hash))
            .await
    }

    async fn rpc(r: &RpcDispatcher, method: &str, params: Value) -> Value {
        let req = RpcRequestFrame {
            id: "cfg-test".to_owned(),
            method: method.to_owned(),
            params,
        };
        match r.handle_request(&req).await {
            RpcDispatchOutcome::Handled(data) => data,
            bad => panic!("unexpected reply: {bad:?}"),
        }
    }

    #[tokio::test]
    async fn per_scope_reads_and_all_wire_writes_redact_credentials_without_losing_them() {
        let r = RpcDispatcher::new();
        let old = rpc(&r, "config.get", json!({})).await;
        let settings = json!({"models":{"providers":{"example":{
            "apiKey":"one-fixture","headers":{"Authorization":"two-fixture"},"baseUrl":"https://user:three-fixture@example.invalid/",
            "accounts":[{"id":"a","access_token":"four-fixture"},{"id":"b","password":"five-fixture"}]
        }}},"env":{"EXAMPLE":"six-fixture"},"session":{"mainKey":"main"},"privateField":"not-public"});
        let updated = rpc(
            &r,
            "config.set",
            json!({"raw":settings.to_string(),"baseHash":old["hash"]}),
        )
        .await;
        let read = rpc(&r, "config.get", json!({})).await;
        assert_eq!(read["hash"], updated["hash"]);
        assert_eq!(
            read["config"]["models"]["providers"]["example"]["apiKey"],
            HIDDEN
        );
        assert_eq!(
            serde_json::from_str::<Value>(read["raw"].as_str().unwrap()).unwrap(),
            read["config"]
        );
        let again = rpc(
            &r,
            "config.set",
            json!({"raw":read["raw"],"baseHash":read["hash"]}),
        )
        .await;
        assert_eq!(r.config.get_snapshot().await.config, settings);
        let patched = rpc(
            &r,
            "config.patch",
            json!({"raw":"{\"ui\":{\"seamColor\":\"#123456\"}}","baseHash":again["hash"]}),
        )
        .await;
        let applied = rpc(
            &r,
            "config.apply",
            json!({"raw":"{\"tts\":{\"maxTextLength\":500}}","baseHash":patched["hash"]}),
        )
        .await;
        for view in [updated, read, again, patched, applied] {
            assert!(!view.to_string().contains("-fixture"));
        }
        let req = RpcRequestFrame {
            id: "reader".into(),
            method: "config.get".into(),
            params: json!({}),
        };
        let RpcDispatchOutcome::Handled(view) = r.config_view(&req, false).await else {
            panic!("read")
        };
        assert_eq!(view["config"]["session"]["mainKey"], "main");
        for field in ["raw", "parsed", "path"] {
            assert!(view[field].is_null());
        }
        assert!(!view.to_string().contains("not-public"));
        assert!(!view.to_string().contains("providers"));
    }

    #[tokio::test]
    async fn reject_moved_sentinel_and_stale_or_redirected_config() {
        let r = ConfigRegistry::new();
        patch(&r,json!({"auth":{"token":"in-memory"},"accounts":[{"id":1,"apiKey":"one"},{"id":2,"apiKey":"two"}]})).await.unwrap();
        let initial = r.get_snapshot().await;
        for change in [
            json!({"accounts":[{"id":2,"apiKey":HIDDEN},{"id":1,"apiKey":HIDDEN}]}),
            json!({"config":{"storePath":"memory://different"},"auth":HIDDEN}),
            json!({"config":{"storePath":"memory://one","store_path":"memory://two"}}),
            json!({"missingToken":HIDDEN}),
            json!({"session":{"mainKey":HIDDEN}}),
        ] {
            assert!(patch(&r, change).await.is_err());
        }
        assert_eq!(initial.hash, r.get_snapshot().await.hash);
        let stale = r.patch("{}".into(), Some("invalid".into())).await;
        assert!(stale.is_err());
    }

    #[tokio::test]
    async fn disk_cas_and_reload_never_replace_malformed_or_unrelated_data() {
        let (dir, path) = fixture();
        let r = ConfigRegistry::new();
        let switch = json!({"config":{"storePath":path}});
        for invalid in [
            "{",
            "null",
            "[]",
            r#"{"other":true}"#,
            r#"{"config":null,"updatedAtMs":1}"#,
            r#"{"config":{"config":{"storePath":"memory://else"}},"updatedAtMs":1}"#,
        ] {
            std::fs::write(&path, invalid).unwrap();
            assert!(patch(&r, switch.clone()).await.is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
            assert_eq!(r.get_snapshot().await.path, CONFIG_STORE_PATH);
        }
        std::fs::remove_file(&path).unwrap();
        let initial = patch(&r, switch.clone()).await.unwrap();
        let other = ConfigRegistry::new();
        patch(&other, switch).await.unwrap();
        patch(&other, json!({"external":"new"})).await.unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(patch(&r, json!({"local":"stale"})).await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(r.get_snapshot().await.hash, initial.hash);
        let loaded = r.reload_from_store().await.unwrap();
        assert_eq!(loaded.config["external"], "new");
        std::fs::write(&path, "broken").unwrap();
        assert!(r.reload_from_store().await.is_err());
        assert_eq!(r.get_snapshot().await.hash, loaded.hash);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_single_same_revision_writer_wins_with_matching_disk_state() {
        let (dir, path) = fixture();
        let r = ConfigRegistry::new();
        let initial = patch(&r, json!({"config":{"storePath":path}}))
            .await
            .unwrap();
        let mutation = |number| {
            r.patch(
                json!({"serial":number}).to_string(),
                Some(initial.hash.clone()),
            )
        };
        let (a, b) = tokio::join!(mutation(1), mutation(2));
        assert_ne!(a.is_ok(), b.is_ok());
        let actual = r.get_snapshot().await;
        assert_eq!(actual.hash, a.or(b).unwrap().hash);
        assert_eq!(
            actual.config,
            read_store(path.to_str().unwrap()).unwrap().unwrap().config
        );
        let too_large = "x".repeat(LIMIT);
        let prev = std::fs::read(&path).unwrap();
        assert!(patch(&r, json!({"x":too_large})).await.is_err());
        assert_eq!(prev, std::fs::read(&path).unwrap());
        assert_eq!(r.get_snapshot().await.hash, actual.hash);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn store_link_and_ancestor_link_are_rejected() {
        let (dir, path) = fixture();
        let redirected = dir.join("redirected");
        std::os::unix::fs::symlink(&dir, &redirected).unwrap();
        std::os::unix::fs::symlink("other", &path).unwrap();
        let r = ConfigRegistry::new();
        for item in [path.clone(), redirected.join("else")] {
            assert!(patch(&r, json!({"config":{"storePath":item}}))
                .await
                .is_err());
        }
        assert!(!dir.join("other").exists());
        assert!(!dir.join("else").exists());
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(&redirected).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
