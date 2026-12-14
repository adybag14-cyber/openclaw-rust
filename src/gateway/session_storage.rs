//! Status only, for one local session registry. The optional state backend
//! isn't this database. Never follow an operator-selected path or inspect
//! other stores, expose their paths, or request background maintenance.
use super::*;

const LOCAL_STORE: &str = "local://session-registry";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Census {
    bytes: usize,
    hot: usize,
}

// The caller always holds SessionRegistry::runtime. A tiny interior lock
// lets transaction helpers borrowing &SessionRuntimeState install the
// matching pair together without leaking any store data into serialized
// state. If publication fails, report unavailable, never guessed counts.
#[derive(Debug, Default)]
pub(super) struct Installed(std::sync::Mutex<Option<Census>>);

impl Clone for Installed {
    fn clone(&self) -> Self {
        Self(std::sync::Mutex::new(self.read()))
    }
}

impl Installed {
    fn read(&self) -> Option<Census> {
        *self.0.lock().ok()?
    }

    fn set(&self, value: Option<Census>) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = value;
        }
    }

    pub(super) fn clear(&self) {
        self.set(None);
    }

    pub(super) fn published(&self, bytes: usize, entries: &[SessionEntry]) {
        self.set(census(bytes, entries.iter()));
    }
}

// One hot transcript per distinct window with at least one retained
// event. Hiding a conversation in the sidebar is NOT cold storage.
// Reject ambiguous ownership instead of leaking aggregate traffic.
fn census<'a>(bytes: usize, entries: impl Iterator<Item = &'a SessionEntry>) -> Option<Census> {
    let mut windows = HashSet::new();
    for row in entries {
        if row.session_id.trim().is_empty()
            || row.key.trim().is_empty()
            || row
                .agent_id
                .as_deref()
                .is_some_and(|id| id != DEFAULT_AGENT_ID)
            || resolve_agent_id_from_session_key_input(&row.key).ok()? != DEFAULT_AGENT_ID
        {
            return None;
        }
        if !row.history.is_empty() || row.alternate_paths.iter().any(|p| !p.is_empty()) {
            windows.insert(row.session_id.as_str());
        }
    }
    Some(Census {
        bytes,
        hot: windows.len(),
    })
}

fn view(memory: bool, counts: Census) -> Value {
    json!({
        "agents":[{
            "agentId":DEFAULT_AGENT_ID,
            "storePath":if memory { SESSION_STORE_PATH } else { LOCAL_STORE },
            "hotTranscripts":counts.hot,
            "coldTranscripts":0,
            "databaseBytes":counts.bytes,
            "walBytes":0,"archiveBytes":0,"embeddedArchiveBytes":0
        }],
        "maintenance":{
            "running":false,
            "lastStartedAt":null,"lastCompletedAt":null,"lastError":null,
            "archivedTranscripts":0,"externalizedTranscripts":0
        }
    })
}

pub(crate) fn handles(name: &str) -> bool {
    normalize(name) == "sessions.storage.status"
}

pub(super) fn local_only(cfg: &Value) -> bool {
    let allowlist = cfg.pointer("/agents/list");
    if cfg.get("agents").is_some_and(|v| !v.is_object())
        || cfg.get("session").is_some_and(|v| !v.is_object())
        || cfg
            .pointer("/agents/defaults/id")
            .is_some_and(|v| v != DEFAULT_AGENT_ID)
    {
        return false;
    }
    let mut paths = ["storePath", "store_path", "statePath", "state_path"]
        .into_iter()
        .filter_map(|k| cfg.get("session")?.get(k));
    if let Some(selected) = paths.next() {
        if paths.next().is_some()
            || selected
                .as_str()
                .is_none_or(|p| p.trim().is_empty() || p != p.trim() || p.len() > 2048)
        {
            return false;
        }
    }
    allowlist.is_none_or(|ids| {
        ids.as_array().is_some_and(|list| {
            list.is_empty()
                || (list.len() == 1
                    && list[0].get("id").and_then(Value::as_str) == Some(DEFAULT_AGENT_ID))
        })
    }) && current_default_agent_id_from_config(cfg) == DEFAULT_AGENT_ID
        && cfg.pointer("/agents/ownership").is_none()
        && cfg.pointer("/gateway/roles/definitions").is_none()
        && cfg.pointer("/session/store").is_none()
        && cfg.pointer("/session/coldStorage").is_none()
        && cfg.pointer("/session/maintenance").is_none()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

impl RpcDispatcher {
    pub(crate) async fn session_storage_status<T>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        authority: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        let unavailable =
            || RpcDispatchOutcome::internal_error("local session storage is not available");
        if !handles(&req.method)
            || !principal.is_some_and(|p| p.admin && tool_usage::hex64(&p.verified_key_id))
            || session_ops::parse::<Empty>(req).is_err()
        {
            return RpcDispatchOutcome::bad_request("unsupported local session storage request");
        }
        let config = self.config.state.lock().await;
        let cfg = &config.config;
        if !local_only(cfg) {
            return unavailable();
        }
        let selected = session_runtime_config_from_config(cfg).store_path;
        let runtime = self.sessions.runtime.lock().await;
        if runtime.store_path != selected.as_deref().unwrap_or(SESSION_STORE_PATH) {
            return unavailable();
        }
        let memory = session_store_path_is_memory(&runtime.store_path);
        // Keep the read fence through the final authority check. A pending
        // mutation cannot combine new in-memory rows with old disk bytes.
        let entries = self.sessions.entries.lock().await;
        let counts = if memory {
            census(0, entries.values())
        } else {
            runtime.installed.read()
        };
        let Some(counts) = counts else {
            return unavailable();
        };
        let Some(_lease) = authority() else {
            return unavailable();
        };
        RpcDispatchOutcome::Handled(view(memory, counts))
    }
}

#[cfg(test)]
mod tests {
    use super::super::cron_v4::tests::frame;
    use super::super::tests::patch_config;
    use super::*;

    const METHOD: &str = "sessions.storage.status";

    fn admin() -> session_feedback::Principal {
        session_feedback::Principal {
            verified_key_id: "7".repeat(64),
            admin: true,
            writer: false,
        }
    }

    fn event() -> SessionHistoryEvent {
        SessionHistoryEvent {
            usage: None,
            at_ms: 23,
            kind: SessionHistoryKind::Send,
            request_id: Some("private-run".into()),
            text: Some("private-text".into()),
            source: None,
            channel: Some("webchat".into()),
            action: None,
            command: None,
            risk_score: None,
            to: None,
            account_id: None,
            thread_id: None,
            reply_back: None,
        }
    }

    async fn read(rpc: &RpcDispatcher) -> RpcDispatchOutcome {
        rpc.session_storage_status(&frame(METHOD, json!({})), Some(&admin()), || Some(()))
            .await
    }

    async fn status(rpc: &RpcDispatcher) -> Value {
        match read(rpc).await {
            RpcDispatchOutcome::Handled(result) => {
                assert!(!result.to_string().contains("private-"));
                result
            }
            e => panic!("storage unavailable: {e:?}"),
        }
    }

    #[tokio::test]
    async fn no_unsigned_legacy_extra_fields_or_expired_admission() {
        let rpc = RpcDispatcher::new();
        let req = frame(METHOD, json!({}));
        let writer = session_feedback::Principal {
            admin: false,
            writer: true,
            ..admin()
        };
        let malformed = session_feedback::Principal {
            verified_key_id: "not-verified".into(),
            ..admin()
        };
        for who in [None, Some(&writer), Some(&malformed)] {
            assert!(matches!(
                rpc.session_storage_status(&req, who, || Some(())).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert!(matches!(
            rpc.handle_request(&req).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        assert!(matches!(
            rpc.session_storage_status(&req, Some(&admin()), || None::<()>)
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
        for input in [
            json!({"run":true}),
            json!({"storePath":"private-path"}),
            json!({"agentId":"main"}),
            json!([]),
            Value::Null,
        ] {
            assert!(matches!(
                rpc.session_storage_status(&frame(METHOD, input), Some(&admin()), || Some(()))
                    .await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert!(!handles("sessions.storage.run"));
        assert!(rpc.sessions.entries.lock().await.is_empty());
    }

    #[test]
    fn unknown_ownership_and_other_backends_are_not_local() {
        for cfg in [
            json!({"agents":{"list":[{"id":"main"},{"id":"second"}]}}),
            json!({"agents":{"list":[{"id":"main"},{"id":"main"}]}}),
            json!({"agents":{"ownership":{}}}),
            json!({"agents":{"defaults":{"id":"other"}}}),
            json!({"session":{"store":"other"}}),
            json!({"session":{"storePath":1}}),
            json!({"session":{"storePath":"memory://own","statePath":"memory://own"}}),
            json!({"session":{"coldStorage":{}}}),
            json!({"gateway":{"roles":{"definitions":{}}}}),
        ] {
            assert!(!local_only(&cfg));
        }
        assert!(local_only(&json!({"agents":{"list":[{"id":"main"}]}})));
        let mut bad = SessionEntry::new("agent:other:main");
        bad.agent_id = None;
        assert!(census(0, [&bad].into_iter()).is_none());
        bad.key = "agent:main:main".into();
        bad.agent_id = Some("other".into());
        assert!(census(0, [&bad].into_iter()).is_none());
        bad.agent_id = None;
        bad.session_id.clear();
        assert!(census(0, [&bad].into_iter()).is_none());
    }

    #[tokio::test]
    async fn counts_distinct_nonempty_windows_not_messages_or_sidebar_visibility() {
        let rpc = RpcDispatcher::new();
        let initial = status(&rpc).await;
        assert_eq!(initial["agents"][0]["hotTranscripts"], 0);
        let mut a = SessionEntry::new("agent:main:main");
        a.push_history(event());
        a.push_history(event());
        a.sidebar.archive(true, 30);
        let mut b = SessionEntry::new("agent:main:session:private-b");
        b.alternate_paths.push(vec![event()]);
        let mut duplicate = b.clone();
        duplicate.key = "agent:main:session:private-duplicate".into();
        let empty = SessionEntry::new("agent:main:session:private-empty");
        for row in [a, b, duplicate, empty] {
            rpc.sessions
                .entries
                .lock()
                .await
                .insert(row.key.clone(), row);
        }
        let live = status(&rpc).await;
        assert_eq!(live["agents"][0]["hotTranscripts"], 2);
        assert_eq!(live["agents"][0]["databaseBytes"], 0);
        assert_eq!(live["agents"][0]["coldTranscripts"], 0);
        assert_eq!(live["agents"][0]["storePath"], SESSION_STORE_PATH);
        assert_eq!(live, status(&rpc).await);
        println!("session-census-memory:{}", json!([initial, live]));
        let foreign = SessionEntry::new("agent:other:main");
        rpc.sessions
            .entries
            .lock()
            .await
            .insert(foreign.key.clone(), foreign);
        assert!(matches!(read(&rpc).await, RpcDispatchOutcome::Error { .. }));
    }

    #[tokio::test]
    async fn installed_bytes_and_windows_advance_together_and_reopen_without_path_disclosure() {
        let dir = std::env::temp_dir().join(format!("private-census-{}", next_session_id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("private-store.json");
        let cfg = json!({"session":{"storePath":path}});
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, cfg.clone()).await;
        rpc.sync_session_runtime_from_config().await.unwrap();
        let before = status(&rpc).await;
        let bytes = std::fs::metadata(&path).unwrap().len();
        assert_eq!(before["agents"][0]["databaseBytes"], bytes);
        let mut row = SessionEntry::new("agent:main:main");
        row.push_history(event());
        rpc.sessions
            .entries
            .lock()
            .await
            .insert(row.key.clone(), row);
        assert_eq!(before, status(&rpc).await);
        rpc.sessions.persist_entries_snapshot().await;
        let after = status(&rpc).await;
        let disk = std::fs::read(&path).unwrap();
        let agent = &after["agents"][0];
        assert_eq!(agent["databaseBytes"], disk.len());
        assert!((disk.len() as u64) > bytes);
        assert_eq!(agent["hotTranscripts"], 1);
        assert_eq!(agent["storePath"], LOCAL_STORE);
        assert_eq!(std::fs::read(&path).unwrap(), disk);
        let reopened = RpcDispatcher::new();
        patch_config(&reopened, cfg).await;
        reopened.sync_session_runtime_from_config().await.unwrap();
        assert_eq!(after, status(&reopened).await);
        println!(
            "session-census-fixture:{}",
            json!([before, after, status(&RpcDispatcher::new()).await])
        );
        // The read itself neither stats nor recreates this file. Status
        // is the last successful publication, not an external disk scan.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(after, status(&rpc).await);
        assert!(!path.exists());
        std::fs::create_dir(&path).unwrap();
        {
            let rt = rpc.sessions.runtime.lock().await;
            let mut entries = rpc.sessions.entries.lock().await;
            assert!(local_chat::install(
                &rt,
                &mut entries,
                SessionEntry::new("agent:main:session:rollback")
            )
            .is_err());
            assert_eq!(entries.len(), 1);
        }
        assert_eq!(after, status(&rpc).await);
        rpc.sessions.persist_entries_snapshot().await;
        assert!(matches!(read(&rpc).await, RpcDispatchOutcome::Error { .. }));
        std::fs::remove_dir(&path).unwrap();
        rpc.sessions.persist_entries_snapshot().await;
        assert_eq!(after, status(&rpc).await);
        let other = dir.join("private-other.json");
        patch_config(&rpc, json!({"session":{"storePath":other}})).await;
        assert!(matches!(read(&rpc).await, RpcDispatchOutcome::Error { .. }));
        assert!(!other.exists());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
