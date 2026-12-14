//! Single-owner sidebar edits. One local store transaction, with explicit
//! per-target outcomes. Never batch policy changes or create missing chats.
use super::*;
use session_groups::{name, save, Catalog};

type Checked<T> = Result<T, RpcDispatchOutcome>;
const KEYS: [&str; 5] = ["archived", "category", "pinned", "unread", "snoozedUntil"];
const MATCH: [&str; 5] = [
    "key",
    "agentId",
    "expectedCategory",
    "expectedSessionId",
    "expectedMarkedUnreadAt",
];
const MAX_JS_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Sidebar {
    #[serde(skip_serializing_if = "Option::is_none")]
    archived_at: Option<u64>,
    pinned_at: Option<u64>,
    snoozed_at: Option<u64>,
    snoozed_until: Option<u64>,
    last_read_at: Option<u64>,
    marked_unread_at: Option<u64>,
}
pub(super) fn can_archive(row: &SessionEntry) -> bool {
    row.key != "agent:main:main"
        && session_ops::local_key(&row.key, DEFAULT_AGENT_ID)
        && row
            .agent_id
            .as_deref()
            .is_none_or(|id| id.eq_ignore_ascii_case(DEFAULT_AGENT_ID))
        && row.spawned_by.is_none()
        && row.exec_node.is_none()
        && row.exec_host.is_none()
        && row.last_to.is_none()
        && row.last_account_id.is_none()
        && row.last_thread_id.is_none()
}
impl Sidebar {
    pub(super) fn archived(&self) -> bool {
        self.archived_at.is_some()
    }
    pub(super) fn archive(&mut self, archive: bool, now: u64) {
        self.archived_at = archive.then_some(self.archived_at.unwrap_or(now));
        if archive {
            self.snoozed_until = None;
            self.snoozed_at = None;
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn shared_pin(&self) -> u64 {
        self.pinned_at.unwrap_or_default()
    }

    pub(super) fn snoozed(&self, now: u64) -> bool {
        self.snoozed_until.is_some_and(|wake| wake > now)
    }

    pub(super) fn project(&self, row: &mut Value) {
        if let Some(ts) = self.archived_at {
            row["archived"] = json!(true);
            row["archivedAt"] = json!(ts);
            row["archiveReason"] = json!("manual");
        }
        if let Some(ts) = self.pinned_at {
            row["pinned"] = json!(true);
            row["pinnedAt"] = json!(ts);
        }
        if self.snoozed(now_ms()) {
            if let (Some(start), Some(wake)) = (self.snoozed_at, self.snoozed_until) {
                row["snoozedAt"] = json!(start);
                row["snoozedUntil"] = json!(wake);
            }
        }
        if let Some(ts) = self.last_read_at {
            row["unread"] = json!(false);
            row["lastReadAt"] = json!(ts);
        }
        if let Some(ts) = self.marked_unread_at {
            row["unread"] = json!(true);
            row["markedUnreadAt"] = json!(ts);
        }
    }
}

fn reject() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request(
        "expected a local sidebar edit with valid targets and supported fields",
    )
}

fn optional_text(value: &Value, key: &str) -> Checked<Option<String>> {
    match value.get(key) {
        None => Ok(None),
        Some(item) => item
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
            .map(|s| Some(s.to_owned()))
            .ok_or_else(reject),
    }
}

fn stamp(value: &Value, field: &str, min: u64) -> Checked<Option<Option<u64>>> {
    match value.get(field) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => v
            .as_u64()
            .filter(|n| (min..=MAX_JS_INTEGER).contains(n))
            .map(|n| Some(Some(n)))
            .ok_or_else(reject),
    }
}

fn category(value: &Value, field: &str) -> Checked<Option<Option<String>>> {
    match value.get(field) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(name(s)?))),
        _ => Err(reject()),
    }
}

fn boolean(value: &Value, key: &str) -> Checked<Option<bool>> {
    value
        .get(key)
        .map(|v| v.as_bool().ok_or_else(reject))
        .transpose()
}

pub(super) struct Target {
    pub(super) key: String,
    session_id: Option<String>,
    category: Option<Option<String>>,
    marker: Option<Option<u64>>,
}

impl Target {
    pub(super) fn parse(value: &Value) -> Checked<Self> {
        if !value
            .as_object()
            .is_some_and(|m| m.keys().all(|key| MATCH.contains(&key.as_str())))
        {
            return Err(reject());
        }
        let key = optional_text(value, "key")?.ok_or_else(reject)?;
        let agent = optional_text(value, "agentId")?;
        Ok(Self {
            key: local_chat::check_agent(&key, agent.as_deref())
                .map_err(RpcDispatchOutcome::bad_request)?,
            session_id: optional_text(value, "expectedSessionId")?,
            category: category(value, "expectedCategory")?,
            marker: stamp(value, "expectedMarkedUnreadAt", 0)?,
        })
    }

    pub(super) fn matches(&self, row: &SessionEntry) -> bool {
        self.session_id
            .as_ref()
            .is_none_or(|id| id == &row.session_id)
            && self
                .category
                .as_ref()
                .is_none_or(|expect| expect == &row.category)
            && self
                .marker
                .is_none_or(|expect| expect == row.sidebar.marked_unread_at)
    }
}

struct Change {
    archived: Option<bool>,
    category: Option<Option<String>>,
    pinned: Option<bool>,
    unread: Option<bool>,
    wake: Option<Option<u64>>,
}

impl Change {
    fn parse(value: &Value) -> Checked<Self> {
        if !value
            .as_object()
            .is_some_and(|m| !m.is_empty() && m.keys().all(|key| KEYS.contains(&key.as_str())))
        {
            return Err(reject());
        }
        Ok(Self {
            archived: boolean(value, "archived")?,
            category: category(value, "category")?,
            pinned: boolean(value, "pinned")?,
            unread: boolean(value, "unread")?,
            wake: stamp(value, "snoozedUntil", 1)?,
        })
    }

    fn apply(&self, entry: &mut SessionEntry, groups: &mut Catalog, now: u64) -> Checked<()> {
        if let Some(label) = &self.category {
            if let Some(label) = label {
                groups.register(label.clone())?;
            }
            entry.category.clone_from(label);
        }
        let state = &mut entry.sidebar;
        if let Some(archived) = self.archived {
            state.archive(archived, now);
        }
        if self.wake.flatten().is_some() && state.archived() {
            return Err(reject());
        }
        if let Some(pinned) = self.pinned {
            state.pinned_at = pinned.then_some(state.pinned_at.unwrap_or(now));
        }
        if let Some(wake) = self.wake {
            state.snoozed_until = wake.filter(|n| *n > now);
            state.snoozed_at = state.snoozed_until.map(|_| now);
        }
        if let Some(unread) = self.unread {
            // Monotonic for consecutive manual marks on the same clock tick.
            let next = now.max(
                state
                    .marked_unread_at
                    .into_iter()
                    .chain(state.last_read_at)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1),
            );
            state.marked_unread_at = unread.then_some(next);
            if !unread {
                state.last_read_at = Some(next);
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    targets: Vec<Value>,
    patch: Value,
}

pub(super) fn sidebar_edit(params: &Value) -> bool {
    params.as_object().is_some_and(|m| {
        m.keys()
            .any(|key| KEYS.contains(&key.as_str()) || key.starts_with("expected"))
    })
}

impl RpcDispatcher {
    pub(super) async fn patch_many(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let batch = match self.session_params::<Batch>(req).await {
            Ok(input) => input,
            Err(e) => return e,
        };
        self.patch_sidebar(batch, false).await.unwrap_or_else(|e| e)
    }

    pub(super) async fn patch_one(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let Some(input) = req.params.as_object() else {
            return reject();
        };
        let mut target = json!({});
        let mut patch = json!({});
        for (k, v) in input {
            if KEYS.contains(&k.as_str()) {
                patch[k] = v.clone()
            } else {
                target[k] = v.clone()
            }
        }
        self.patch_sidebar(
            Batch {
                targets: vec![target],
                patch,
            },
            true,
        )
        .await
        .unwrap_or_else(|e| e)
    }

    async fn patch_sidebar(&self, batch: Batch, single: bool) -> Checked<RpcDispatchOutcome> {
        if !(1..=100).contains(&batch.targets.len()) {
            return Err(reject());
        }
        let change = Change::parse(&batch.patch)?;
        let mut seen = HashSet::new();
        let mut targets = Vec::with_capacity(batch.targets.len());
        for value in batch.targets {
            let target = Target::parse(&value)?;
            if !seen.insert(target.key.clone())
                || (target.marker.is_some() && change.unread != Some(false))
            {
                return Err(reject());
            }
            targets.push(target);
        }
        // Archive is a separate compare-and-set operation, never an
        // implicit add-on to an ordinary label or permission edit.
        if change.archived.is_some()
            && (batch.patch.as_object().is_none_or(|p| p.len() != 1)
                || targets.iter().any(|t| t.session_id.is_none()))
        {
            return Err(reject());
        }
        let agent_runs = if change.archived.is_some() {
            Some(self.agent_runs.state.lock().await)
        } else {
            None
        };
        let chat = if change.archived.is_some() {
            Some(self.chat.state.lock().await)
        } else {
            None
        };
        let mut state = self.sessions.runtime.lock().await;
        let mut rows = self.sessions.entries.lock().await;
        let mut next = rows.clone();
        let mut groups = state.groups.clone();
        let mut outcomes = Vec::with_capacity(targets.len());
        let mut commit = false;
        let now = now_ms();
        let mut payload = None;
        for target in targets {
            if let Some(row) = next.get_mut(&target.key).filter(|row| {
                target.matches(row)
                    && (change.archived.is_none()
                        || (can_archive(row)
                            && !agent_runs.as_ref().is_some_and(|state| {
                                state.entries.values().any(|run| run.status == "in_flight")
                            })
                            && !chat.as_ref().is_some_and(|state| {
                                state.runs_by_id.values().any(|run| {
                                    run.session_key == target.key
                                        && run.status == ChatRunStatus::InFlight
                                })
                            })))
            }) {
                change.apply(row, &mut groups, now)?;
                commit = true;
                if single {
                    payload = Some(
                        json!({"ok":true,"key":row.key,"path":SESSION_STORE_PATH,"entry":session_ops::project(row,false,false)}),
                    );
                }
                outcomes.push(json!({"key":target.key,"agentId":DEFAULT_AGENT_ID,"ok":true}));
            } else {
                let reason = "session missing or changed before patch; reload and retry";
                if single {
                    return Err(RpcDispatchOutcome::bad_request(reason));
                }
                outcomes.push(
                    json!({"key":target.key,"agentId":DEFAULT_AGENT_ID,"ok":false,
                    "error":{"code":"INVALID_REQUEST","message":reason}}),
                );
            }
        }
        if commit {
            save(&state.store_path, &next, &groups)?;
            state.groups = groups;
            *rows = next;
        }
        Ok(RpcDispatchOutcome::Handled(
            payload.unwrap_or_else(|| json!({"outcomes":outcomes})),
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::super::{
        chat_reads::tests::{read, request},
        tests::patch_config,
    };
    use super::*;

    async fn list(r: &RpcDispatcher, snoozed: bool) -> Value {
        let args = RpcRequestFrame {
            id: "list".into(),
            method: "sessions.list".into(),
            params: json!({"rowMode":"sidebar","snoozedOnly":snoozed}),
        };
        match r.list_v4(&args).await {
            RpcDispatchOutcome::Handled(page) => page,
            bad => panic!("unexpected result {bad:?}"),
        }
    }

    #[tokio::test]
    async fn partial_batches_markers_and_revisions_survive_exact_occurrence_checks() {
        let r = RpcDispatcher::new();
        let first = read(&r, "sessions.create", json!({"key":"main"})).await;
        let other = read(
            &r,
            "sessions.create",
            json!({"key":"agent:main:session:two","category":"Other"}),
        )
        .await;
        let initial = list(&r, false).await;
        let good =
            json!({"key":"main","expectedSessionId":first["sessionId"],"expectedCategory":null});
        let stale = json!({"key":other["key"],"expectedSessionId":first["sessionId"]});
        let batch=read(&r,"sessions.patchMany",json!({"targets":[good,stale],
            "patch":{"category":"New","pinned":true,"unread":true,"snoozedUntil":now_ms()+600_000}})).await;
        assert_eq!(batch["outcomes"][0]["ok"], true);
        assert_eq!(batch["outcomes"][1]["ok"], false);
        let active = list(&r, false).await;
        assert_ne!(active["rowsRevision"], initial["rowsRevision"]);
        assert_eq!(active["count"], 1);
        assert_eq!(active["sessions"][0]["category"], "Other");
        let sleeping = list(&r, true).await;
        assert_eq!(sleeping["count"], 1);
        let row = &sleeping["sessions"][0];
        let marker = row["markedUnreadAt"].as_u64().unwrap();
        assert_eq!(row["pinned"], true);
        assert_eq!(row["category"], "New");
        let next = read(&r, "sessions.patch", json!({"key":"main","unread":true})).await;
        let expected = next["entry"]["markedUnreadAt"].as_u64().unwrap();
        assert!(expected > marker);
        let changed=read(&r,"sessions.patchMany",json!({"targets":[{"key":"main","expectedMarkedUnreadAt":marker},{"key":other["key"],"expectedCategory":null}],"patch":{"unread":false}})).await;
        assert!(changed["outcomes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["ok"] == false));
        assert_eq!(
            list(&r, true).await["sessions"][0]["markedUnreadAt"],
            expected
        );
        let awake=read(&r,"sessions.patch",json!({"key":"main","expectedMarkedUnreadAt":expected,"expectedCategory":"New","category":null,"pinned":false,"snoozedUntil":null,"unread":false})).await;
        assert_eq!(awake["entry"]["unread"], false);
        assert!(awake["entry"].get("markedUnreadAt").is_none());
        assert_eq!(list(&r, true).await["count"], 0);
        assert_eq!(list(&r, false).await["count"], 2);
        println!(
            "batch-fixture:{}",
            json!([batch, row, changed, awake["entry"]])
        );
    }

    #[tokio::test]
    async fn unsupported_policy_scope_and_duplicate_aliases_do_not_commit() {
        let r = RpcDispatcher::new();
        read(&r, "sessions.create", json!({"key":"main"})).await;
        let before = list(&r, false).await;
        for payload in [
            json!({"targets":[],"patch":{"unread":true}}),
            json!({"targets":[{"key":"main"},{"key":"agent:main:main"}],"patch":{"unread":true}}),
            json!({"targets":[{"key":"main","agentId":"other"}],"patch":{"pinned":true}}),
            json!({"targets":[{"key":"main"}],"patch":{"pinned":true,"execHost":"host"}}),
            json!({"targets":[{"key":"main","expectedMarkedUnreadAt":null}],"patch":{"pinned":true}}),
            json!({"targets":[{"key":"main"}],"patch":{"snoozedUntil":0}}),
            json!({"targets":[{"key":"main"}],"patch":{}}),
            json!({"targets":[{"key":"main"}],"patch":{"pinned":null}}),
            json!({"targets":[{"key":"main","expectedLifecycleRevision":null}],"patch":{"unread":true}}),
        ] {
            assert!(matches!(
                request(&r, "sessions.patchMany", payload).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert_eq!(
            list(&r, false).await["rowsRevision"],
            before["rowsRevision"]
        );
        let entry = read(&r, "sessions.patch", json!({"key":"main","pinned":true})).await;
        assert_eq!(entry["entry"]["pinned"], true);
        r.sessions.reset("agent:main:main", "reset".into()).await;
        assert!(list(&r, false).await["sessions"][0].get("pinned").is_none());
    }

    #[tokio::test]
    async fn reopen_and_failed_replace_leave_catalog_and_rows_consistent() {
        let dir = std::env::temp_dir().join(format!("batch-{}", next_session_id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("store.json");
        let config = json!({"session":{"storePath":path}});
        let first = RpcDispatcher::new();
        patch_config(&first, config.clone()).await;
        read(&first, "sessions.create", json!({"key":"main"})).await;
        read(
            &first,
            "sessions.patchMany",
            json!({"targets":[{"key":"main"}],"patch":{"category":"Initial","pinned":true}}),
        )
        .await;
        let r = RpcDispatcher::new();
        patch_config(&r, config).await;
        let before = list(&r, false).await;
        assert_eq!(before["sessions"][0]["pinned"], true);
        assert_eq!(before["sessions"][0]["category"], "Initial");
        let backup = dir.join("good.json");
        std::fs::rename(&path, &backup).unwrap();
        std::fs::create_dir(&path).unwrap();
        let err = request(
            &r,
            "sessions.patchMany",
            json!({"targets":[{"key":"main"}],"patch":{"category":"Lost","pinned":false}}),
        )
        .await;
        assert!(matches!(err, RpcDispatchOutcome::Error { .. }));
        assert_eq!(
            before["rowsRevision"],
            list(&r, false).await["rowsRevision"]
        );
        assert!(!read(&r, "sessions.groups.list", json!({}))
            .await
            .to_string()
            .contains("Lost"));
        std::fs::remove_dir(&path).unwrap();
        std::fs::remove_file(&backup).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
