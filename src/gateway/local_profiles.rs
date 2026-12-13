//! A signed local operator gets a device-local profile. This is deliberately
//! not an email identity, SSO account, role grant, or owner impersonation.
use super::*;
use session_feedback::Principal;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};

const DISMISS: &str = "ui.inbox.cronFailed";
const LIMIT: usize = 4 * 1024 * 1024;
const VERSION: &str = "rust.local-profiles.v1";
type Entries = BTreeMap<String, Value>;
type Checked<T> = Result<T, RpcDispatchOutcome>;

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        normalize(method).as_str(),
        "users.self"
            | "users.list"
            | "users.setdisplayname"
            | "users.prefs.get"
            | "users.prefs.set"
            | "users.personalfile.get"
            | "users.personalfile.set"
            | "cron.acknowledgefailure"
    )
}
fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("invalid or unsupported local profile request")
}
fn unavailable() -> RpcDispatchOutcome {
    RpcDispatchOutcome::internal_error("local profile store unavailable or changed")
}
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.encode_utf16().count() <= 256
        && !key.chars().any(char::is_control)
        && !matches!(key, "__proto__" | "prototype" | "constructor")
}
fn digest(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}
fn hex(input: &str) -> bool {
    input.len() == 64
        && input
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_pref(key: &str, value: &Value) -> bool {
    valid_key(key) && value.to_string().len() <= 4096
}
fn valid_name(s: &str) -> bool {
    s.encode_utf16().count() <= 256 && !s.chars().any(char::is_control)
}
fn valid_note(s: &str) -> bool {
    s.encode_utf16().count() <= 4000 && !s.contains('\0')
}

#[derive(Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Profile {
    display_name: Option<String>,
    created_at: u64,
    updated_at: u64,
    prefs: Entries,
    personal: Option<String>,
}

impl Profile {
    fn new() -> Self {
        let now = now_ms();
        Self {
            display_name: None,
            created_at: now,
            updated_at: now,
            prefs: Entries::new(),
            personal: None,
        }
    }
    fn valid(&self) -> bool {
        self.display_name.as_deref().is_none_or(valid_name)
            && self.personal.as_deref().is_none_or(valid_note)
            && self.prefs.len() <= 128
            && self
                .prefs
                .iter()
                .all(|(key, v)| valid_pref(key, v) && !v.is_null())
    }
    fn public(&self, id: &str) -> Value {
        json!({"id":id,"displayName":self.display_name,"avatarMime":null,"mergedInto":null,"createdAt":self.created_at,"updatedAt":self.updated_at,"emails":[],"githubIdentity":null,"hasAvatar":false})
    }
    fn file(&self, id: &str) -> Value {
        json!({"agentId":DEFAULT_AGENT_ID,"profileId":id,"content":self.personal.as_deref().unwrap_or_default(),
            "hash":self.personal.as_ref().map(|s|digest(s.as_bytes())),"missing":self.personal.is_none()})
    }
}

#[derive(Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Disk {
    version: String,
    nonce: String,
    profiles: BTreeMap<String, Profile>,
}

impl Disk {
    fn valid(&self) -> bool {
        self.version == VERSION
            && hex(&self.nonce)
            && self.profiles.len() <= 64
            && self.profiles.iter().all(|(id, p)| hex(id) && p.valid())
    }
    fn identity(&self, principal: &Principal) -> String {
        digest(
            format!(
                "rust.local.profile:v1:{}:{}",
                self.nonce, principal.verified_key_id
            )
            .as_bytes(),
        )
    }
    fn load(path: &Path) -> Checked<Option<Self>> {
        if !config_commit::safe_local_path(path) || path.file_name().is_none() {
            return Err(unavailable());
        }
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.is_file() && meta.len() <= LIMIT as u64 => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o077 != 0 {
                        return Err(unavailable());
                    }
                }
            }
            _ => return Err(unavailable()),
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(LIMIT as u64 + 1).read_to_end(&mut bytes))
            .map_err(|_| unavailable())?;
        if bytes.len() > LIMIT {
            return Err(unavailable());
        }
        let parsed: Self = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        if !parsed.valid() {
            return Err(unavailable());
        }
        Ok(Some(parsed))
    }
}

pub(crate) struct Store {
    path: PathBuf,
    state: Arc<Mutex<Disk>>,
}

impl Store {
    pub(crate) fn open(path: &Path) -> anyhow::Result<Self> {
        let current = Disk::load(path).map_err(|_| {
            anyhow::anyhow!("invalid, nonprivate, or unsupported device profile store")
        })?;
        let disk = if let Some(existing) = current {
            existing
        } else {
            let mut seed = [0; 32];
            getrandom::getrandom(&mut seed)
                .map_err(|_| anyhow::anyhow!("device profile nonce unavailable"))?;
            Disk {
                version: VERSION.to_string(),
                nonce: digest(&seed),
                profiles: BTreeMap::new(),
            }
        };
        Ok(Self {
            path: path.into(),
            state: Arc::new(Mutex::new(disk)),
        })
    }

    async fn execute(&self, principal: &Principal, action: Action) -> Checked<Value> {
        let mut current = self.state.clone().lock_owned().await;
        let id = current.identity(principal);
        let mut next = current.clone();
        if next.profiles.len() >= 64 && !next.profiles.contains_key(&id) {
            return Err(unavailable());
        }
        next.profiles.entry(id.clone()).or_insert_with(Profile::new);
        let response = action.perform(&mut next, &id, principal.admin)?;
        if *current != next {
            if !next.valid() {
                return Err(invalid());
            }
            let path = self.path.clone();
            tokio::task::spawn_blocking(move || {
                let bytes = serde_json::to_vec(&next).map_err(|_| unavailable())?;
                if bytes.len() > LIMIT {
                    return Err(unavailable());
                }
                match Disk::load(&path)? {
                    None if current.profiles.is_empty() => {}
                    Some(saved) if saved == *current => {}
                    _ => return Err(unavailable()),
                }
                crate::atomic_snapshot::replace(&path, &bytes).map_err(|_| unavailable())?;
                *current = next;
                Ok(())
            })
            .await
            .map_err(|_| unavailable())??;
        }
        Ok(response)
    }
}

enum Action {
    SelfView,
    List,
    Display(String, Option<String>),
    Get(Option<Vec<String>>),
    Set(Entries, Entries),
    Personal,
    Write(String, Option<String>),
    Acknowledge(String, u64, bool),
    Stale,
}

fn only(p: &Value, keys: &[&str]) -> Checked<()> {
    if p.as_object()
        .is_some_and(|obj| obj.keys().all(|k| keys.contains(&k.as_str())))
    {
        Ok(())
    } else {
        Err(invalid())
    }
}

impl Action {
    async fn parse(rpc: &RpcDispatcher, req: &RpcRequestFrame) -> Checked<Self> {
        let p = &req.params;
        let method = normalize(&req.method);
        let action = match method.as_str() {
            "users.self" => {
                only(p, &[])?;
                Self::SelfView
            }
            "users.list" => {
                only(p, &[])?;
                Self::List
            }
            "users.setdisplayname" => {
                only(p, &["profileId", "displayName"])?;
                let id = p["profileId"].as_str().ok_or_else(invalid)?;
                let name = match p.get("displayName") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) if valid_name(s) => {
                        Some(s.trim().to_string()).filter(|v| !v.is_empty())
                    }
                    _ => return Err(invalid()),
                };
                Self::Display(id.into(), name)
            }
            "users.prefs.get" => {
                only(p, &["keys"])?;
                let keys: Option<Vec<String>> = p
                    .get("keys")
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()
                    .map_err(|_| invalid())?;
                if let Some(items) = &keys {
                    if items.len() > 32
                        || items.iter().any(|key| !valid_key(key))
                        || items.iter().collect::<HashSet<_>>().len() != items.len()
                    {
                        return Err(invalid());
                    }
                }
                Self::Get(keys)
            }
            "users.prefs.set" => {
                only(p, &["entries", "expectedEntries"])?;
                let entries = |input: &Value| -> Checked<Entries> {
                    let values: Entries =
                        serde_json::from_value(input.clone()).map_err(|_| invalid())?;
                    if values.len() > 32
                        || values.iter().any(|(key, value)| !valid_pref(key, value))
                    {
                        return Err(invalid());
                    }
                    Ok(values)
                };
                let changed = entries(&p["entries"])?;
                if changed.keys().any(|key| {
                    matches!(
                        key.as_str(),
                        DISMISS | "ui.background" | "git.coauthor.organization"
                    )
                }) {
                    return Err(invalid());
                }
                Self::Set(
                    changed,
                    p.get("expectedEntries")
                        .map(entries)
                        .transpose()?
                        .unwrap_or_default(),
                )
            }
            "users.personalfile.get" | "users.personalfile.set" => {
                if p["agentId"] != DEFAULT_AGENT_ID {
                    return Err(invalid());
                }
                if method.ends_with(".get") {
                    only(p, &["agentId"])?;
                    Self::Personal
                } else {
                    only(p, &["agentId", "content", "expectedHash"])?;
                    let expected = match p.get("expectedHash") {
                        Some(Value::Null) => None,
                        Some(Value::String(hash)) if hex(hash) => Some(hash.clone()),
                        _ => return Err(invalid()),
                    };
                    let content = p["content"]
                        .as_str()
                        .filter(|s| valid_note(s))
                        .ok_or_else(invalid)?;
                    Self::Write(content.to_owned(), expected)
                }
            }
            "cron.acknowledgefailure" => {
                only(p, &["id", "adopt", "failedAtMs"])?;
                let id = p["id"]
                    .as_str()
                    .filter(|s| valid_key(s))
                    .ok_or_else(invalid)?;
                let expected = match (p.get("adopt"), p.get("failedAtMs")) {
                    (Some(Value::Bool(true)), None) => None,
                    (None, Some(value)) => Some(value.as_u64().ok_or_else(invalid)?),
                    _ => return Err(invalid()),
                };
                rpc.sync_cron_runtime_from_config()
                    .await
                    .map_err(|_| unavailable())?;
                let state = rpc.cron.state.lock().await;
                let job = state
                    .jobs
                    .get(id)
                    .ok_or_else(|| RpcDispatchOutcome::not_found("cron job not found"))?;
                let latest = job.state.last_run_at_ms.unwrap_or(0);
                if expected.is_some()
                    && (job.state.last_status != Some(CronRunStatus::Error)
                        || expected != Some(latest))
                {
                    Self::Stale
                } else {
                    Self::Acknowledge(id.to_string(), latest, expected.is_none())
                }
            }
            _ => return Err(invalid()),
        };
        Ok(action)
    }

    fn perform(self, disk: &mut Disk, id: &str, admin: bool) -> Checked<Value> {
        if let Self::List = self {
            let profiles = disk
                .profiles
                .iter()
                .filter(|(key, _)| admin || key.as_str() == id)
                .map(|(key, profile)| profile.public(key))
                .collect::<Vec<_>>();
            return Ok(json!({"profiles":profiles}));
        }
        let profile = disk.profiles.get_mut(id).ok_or_else(unavailable)?;
        let now = now_ms().max(profile.updated_at);
        Ok(match self {
            Self::SelfView => json!({"profile":profile.public(id)}),
            Self::Display(profile_id, name) => {
                if profile_id != id {
                    return Err(invalid());
                }
                profile.display_name = name;
                profile.updated_at = now;
                json!({"profile":profile.public(id)})
            }
            Self::Get(keys) => {
                let mut entries = profile.prefs.clone();
                if let Some(keys) = keys {
                    entries.retain(|key, _| keys.contains(key));
                }
                json!({"status":"ok","entries":entries})
            }
            Self::Set(values, expected) => {
                if expected
                    .iter()
                    .any(|(key, v)| profile.prefs.get(key).unwrap_or(&Value::Null) != v)
                {
                    return Ok(json!({"status":"conflict"}));
                }
                for (key, value) in values {
                    if value.is_null() {
                        profile.prefs.remove(&key);
                    } else {
                        profile.prefs.insert(key, value);
                    }
                }
                if profile.prefs.len() > 128 {
                    return Err(invalid());
                }
                json!({"status":"ok"})
            }
            Self::Personal => profile.file(id),
            Self::Write(content, expected) => {
                if profile.personal.as_ref().map(|s| digest(s.as_bytes())) != expected {
                    return Err(RpcDispatchOutcome::bad_request(
                        "personal file changed; re-open before saving",
                    ));
                }
                profile.personal = Some(content);
                profile.file(id)
            }
            Self::Stale => json!({"acknowledgedAtMs":null}),
            Self::Acknowledge(job, latest, adopt) => {
                let pref = profile
                    .prefs
                    .entry(DISMISS.into())
                    .or_insert_with(|| json!({}));
                let entries = pref.as_object_mut().ok_or_else(unavailable)?;
                let recorded = entries
                    .get(&job)
                    .and_then(Value::as_u64)
                    .filter(|n| adopt || *n >= latest)
                    .unwrap_or(latest);
                entries.insert(job, json!(recorded));
                json!({"acknowledgedAtMs":recorded})
            }
            Self::List => unreachable!(),
        })
    }
}

impl RpcDispatcher {
    pub(crate) async fn local_profile(
        &self,
        req: &RpcRequestFrame,
        store: Option<&Store>,
        principal: Option<&Principal>,
    ) -> RpcDispatchOutcome {
        let (Some(store), Some(principal)) = (store, principal) else {
            return RpcDispatchOutcome::bad_request(
                "requires signed authenticated v4 operator and configured local profiles",
            );
        };
        let action = match Action::parse(self, req).await {
            Ok(action) => action,
            Err(e) => return e,
        };
        match store.execute(principal, action).await {
            Ok(data) => RpcDispatchOutcome::Handled(data),
            Err(e) => e,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::super::cron_v4::tests::{add, frame};
    use super::*;

    fn file() -> PathBuf {
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).unwrap();
        std::env::temp_dir().join(format!("device-{:032x}.json", u128::from_le_bytes(random)))
    }

    fn device(c: &str) -> Principal {
        Principal {
            verified_key_id: c.repeat(64),
            admin: false,
        }
    }

    async fn call(
        r: &RpcDispatcher,
        store: &Store,
        who: &Principal,
        method: &str,
        p: Value,
    ) -> Value {
        match r
            .local_profile(&frame(method, p), Some(store), Some(who))
            .await
        {
            RpcDispatchOutcome::Handled(v) => v,
            bad => panic!("unexpected reply {bad:?}"),
        }
    }

    #[tokio::test]
    async fn profile_data_belongs_to_one_proven_device_not_to_the_transport_or_an_admin() {
        let path = file();
        let r = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let a = device("a");
        let b = device("b");
        let me = call(&r, &store, &a, "users.self", json!({})).await;
        let id = &me["profile"]["id"];
        let rename = call(
            &r,
            &store,
            &a,
            "users.setDisplayName",
            json!({"profileId":id,"displayName":"First"}),
        )
        .await;
        let first = call(
            &r,
            &store,
            &a,
            "users.personalFile.get",
            json!({"agentId":"main"}),
        )
        .await;
        assert_eq!(first["missing"], true);
        let note = call(
            &r,
            &store,
            &a,
            "users.personalFile.set",
            json!({"agentId":"main","expectedHash":null,"content":"private note"}),
        )
        .await;
        let write =
            json!({"entries":{"ui.test":{"nested":true}},"expectedEntries":{"ui.test":null}});
        let save = call(&r, &store, &a, "users.prefs.set", write.clone()).await;
        assert_eq!(save["status"], "ok");
        let conflict = call(&r, &store, &a, "users.prefs.set", write).await;
        assert_eq!(conflict["status"], "conflict");
        let get = call(
            &r,
            &store,
            &a,
            "users.prefs.get",
            json!({"keys":["ui.test"]}),
        )
        .await;
        assert_eq!(get["entries"]["ui.test"]["nested"], true);
        let empty = call(&r, &store, &b, "users.prefs.get", json!({})).await;
        assert_eq!(empty["entries"], json!({}));
        let people = call(&r, &store, &b, "users.list", json!({})).await;
        assert_eq!(people["profiles"].as_array().unwrap().len(), 1);
        assert_ne!(&people["profiles"][0]["id"], id);
        let admin = Principal {
            admin: true,
            ..device("b")
        };
        let all = call(&r, &store, &admin, "users.list", json!({})).await;
        assert_eq!(all["profiles"].as_array().unwrap().len(), 2);
        assert!(!all.to_string().contains("private note"));
        assert!(!all.to_string().contains("ui.test"));
        let denied = r
            .local_profile(
                &frame(
                    "users.setDisplayName",
                    json!({"profileId":id,"displayName":"Not mine"}),
                ),
                Some(&store),
                Some(&admin),
            )
            .await;
        assert!(matches!(denied, RpcDispatchOutcome::Error { .. }));
        let other = call(
            &r,
            &store,
            &admin,
            "users.personalFile.get",
            json!({"agentId":"main"}),
        )
        .await;
        assert_eq!(other["missing"], true);
        drop(store);
        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(!disk.contains(&a.verified_key_id));
        let store = Store::open(&path).unwrap();
        let reload = call(
            &r,
            &store,
            &a,
            "users.personalFile.get",
            json!({"agentId":"main"}),
        )
        .await;
        assert_eq!(note, reload);
        let stale = r
            .local_profile(
                &frame(
                    "users.personalFile.set",
                    json!({"agentId":"main","expectedHash":null,"content":"overwritten?"}),
                ),
                Some(&store),
                Some(&a),
            )
            .await;
        assert!(matches!(stale, RpcDispatchOutcome::Error { .. }));
        let clear = call(
            &r,
            &store,
            &a,
            "users.prefs.set",
            json!({"entries":{"ui.test":null}}),
        )
        .await;
        assert_eq!(clear["status"], "ok");
        assert_eq!(
            call(&r, &store, &a, "users.prefs.get", json!({})).await["entries"],
            json!({})
        );
        println!(
            "users-fixture:{}",
            json!([me, rename, all, save, conflict, get, first, note, reload])
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn unavailable_proof_invalid_input_and_external_changes_are_not_accepted() {
        let path = file();
        let r = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let a = device("a");
        let get = frame("users.self", json!({}));
        assert!(matches!(
            r.handle_request(&get).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            r.local_profile(&get, Some(&store), None).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            r.local_profile(&get, None, Some(&a)).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(!path.exists());
        for (m, data) in [
            ("users.prefs.get", json!({"keys":["a","a"]})),
            ("users.prefs.get", json!({"keys":vec!["key";33]})),
            ("users.prefs.set", json!({"entries":{"a":"X".repeat(4095)}})),
            (
                "users.prefs.set",
                json!({"entries":{"__proto__":{"test":1}}}),
            ),
            (
                "users.prefs.set",
                json!({"entries":{"ui.inbox.cronFailed":{}}}),
            ),
            (
                "users.prefs.set",
                json!({"entries":{"git.coauthor.organization":null}}),
            ),
            (
                "users.prefs.set",
                json!({"entries":{"a":"b"},"profileId":"unexpected"}),
            ),
            (
                "users.personalFile.set",
                json!({"agentId":"main","expectedHash":null,"content":"a".repeat(4001)}),
            ),
            ("users.personalFile.get", json!({"agentId":"other"})),
        ] {
            assert!(matches!(
                r.local_profile(&frame(m, data), Some(&store), Some(&a))
                    .await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert!(!path.exists());
        call(&r, &store, &a, "users.self", json!({})).await;
        std::fs::write(&path, "not a profile").unwrap();
        let mutate = frame("users.prefs.set", json!({"entries":{"test":1}}));
        assert!(matches!(
            r.local_profile(&mutate, Some(&store), Some(&a)).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a profile");
        assert!(Store::open(&path).is_err());
        assert_eq!(
            call(&r, &store, &a, "users.prefs.get", json!({})).await["entries"],
            json!({})
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn current_failure_acknowledgement_is_private_and_does_not_mutate_the_job() {
        let path = file();
        let r = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let a = device("a");
        let b = device("b");
        let job = add(&r, "fixture", false).await;
        let id = job["id"].as_str().unwrap();
        {
            let mut state = r.cron.state.lock().await;
            let item = state.jobs.get_mut(id).unwrap();
            item.state.last_run_at_ms = Some(99);
            item.state.last_status = Some(CronRunStatus::Error);
        }
        let ack = "cron.acknowledgeFailure";
        let stale = call(&r, &store, &a, ack, json!({"id":id,"failedAtMs":80})).await;
        assert_eq!(stale, json!({"acknowledgedAtMs":null}));
        let saved = call(&r, &store, &a, ack, json!({"id":id,"failedAtMs":99})).await;
        assert_eq!(saved, json!({"acknowledgedAtMs":99}));
        assert_eq!(
            call(&r, &store, &a, "users.prefs.get", json!({})).await["entries"][DISMISS][id],
            99
        );
        assert_eq!(
            call(&r, &store, &b, "users.prefs.get", json!({})).await["entries"],
            json!({})
        );
        assert_eq!(
            r.cron.state.lock().await.jobs[id].state.last_status,
            Some(CronRunStatus::Error)
        );
        std::fs::remove_file(path).unwrap();
    }
}
