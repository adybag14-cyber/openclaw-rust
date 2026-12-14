//! A signed local operator gets a device-local profile. This is deliberately
//! not an email identity, SSO account, role grant, or owner impersonation.
mod avatar;
mod library;
mod themes;
use super::*;
pub(crate) use library::discovery::handles as is_discovery;
use session_feedback::Principal;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};

const BACKGROUND: &str = "ui.background";

// A profile avatar is not a background asset or HTTP grant. Never accept a
// remote locator, CSS or a custom source through the generic preferences API.
fn valid_background(value: &Value) -> bool {
    let Some(row) = value.as_object() else {
        return false;
    };
    let Some(source) = value["source"].as_object() else {
        return false;
    };
    source.len() == 1
        && matches!(
            source.get("kind").and_then(Value::as_str),
            Some("none" | "theme")
        )
        && row.keys().all(|k| {
            matches!(
                k.as_str(),
                "source" | "showOnNewSession" | "showInSessions" | "visibility" | "presentation"
            )
        })
        && value["showOnNewSession"].is_boolean()
        && value["showInSessions"].is_boolean()
        && value["visibility"]
            .as_f64()
            .is_some_and(|n| (0.0..=1.0).contains(&n))
        && row
            .get("presentation")
            .is_none_or(|v| matches!(v.as_str(), Some("faded" | "full-bleed")))
}

fn canonical_visibility(values: &mut Entries) {
    // JavaScript has one numeric representation for these endpoints. Treat
    // 0, -0.0 and 0.0 alike (similarly for 1) on BOTH sides of CAS.
    if let Some(background) = values.get_mut(BACKGROUND) {
        if let Some(n) = background["visibility"].as_f64() {
            if n == 0.0 || n == 1.0 {
                background["visibility"] = json!(u8::from(n == 1.0));
            }
        }
    }
}
const DISMISS: &str = "ui.inbox.cronFailed";
const LIMIT: usize = 4 * 1024 * 1024;
const VERSION: &str = "rust.local-profiles.v1";
type Entries = BTreeMap<String, Value>;
type Checked<T> = Result<T, RpcDispatchOutcome>;

pub(crate) fn handles(method: &str) -> bool {
    let name = normalize(method);
    is_discovery(&name)
        || matches!(
            name.as_str(),
            "users.self"
                | "users.list"
                | "users.setdisplayname"
                | "users.setavatar"
                | "themes.list"
                | "themes.get"
                | "themes.set"
                | "themes.import"
                | "users.background.get"
                | "users.prefs.get"
                | "users.prefs.set"
                | "users.personalfile.get"
                | "users.personalfile.set"
                | "cron.acknowledgefailure"
                | "skills.library.list"
                | "skills.library.read"
                | "skills.library.save"
                | "skills.library.mutate"
                | "skills.library.upload"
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
    valid_key(key)
        && value.to_string().len() <= 4096
        && (key != BACKGROUND || value.is_null() || valid_background(value))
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    avatar: Option<avatar::Avatar>,
    #[serde(default)]
    library: library::Library,
    #[serde(default, skip_serializing_if = "library::Uploads::is_empty")]
    uploads: library::Uploads,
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
            avatar: None,
            library: library::Library::default(),
            uploads: library::Uploads::default(),
        }
    }
    fn valid(&self) -> bool {
        self.display_name.as_deref().is_none_or(valid_name)
            && self.personal.as_deref().is_none_or(valid_note)
            && self.avatar.as_ref().is_none_or(avatar::Avatar::valid)
            && self.library.valid()
            && self.uploads.valid()
            && self.prefs.len() <= 128
            && self
                .prefs
                .iter()
                .all(|(key, v)| valid_pref(key, v) && !v.is_null())
    }
    fn public(&self, id: &str) -> Value {
        json!({"id":id,"displayName":self.display_name,"avatarMime":self.avatar.as_ref().map(|_|avatar::MIME),"mergedInto":null,"createdAt":self.created_at,"updatedAt":self.updated_at,"emails":[],"githubIdentity":null,"hasAvatar":self.avatar.is_some()})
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
    online: presence::Registry,
    path: PathBuf,
    state: Arc<Mutex<Disk>>,
}

impl Store {
    pub(crate) fn open(path: &Path) -> anyhow::Result<Self> {
        let current = Disk::load(path).map_err(|_| {
            anyhow::anyhow!("invalid, nonprivate, or unsupported device profile store")
        })?;
        let disk = if let Some(existing) = current {
            if existing
                .profiles
                .values()
                .filter_map(|p| p.avatar.as_ref())
                .any(|img| !img.valid_payload())
            {
                anyhow::bail!("invalid local profile image");
            }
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
            online: presence::Registry::default(),
        })
    }

    pub(crate) async fn online(&self, principal: &Principal, id: &str) -> Option<presence::Peer> {
        let owner = self.state.lock().await.identity(principal);
        self.online.join(owner, id)
    }

    pub(super) async fn display_name(&self, id: &str) -> Option<String> {
        self.state
            .lock()
            .await
            .profiles
            .get(id)
            .and_then(|p| p.display_name.clone())
    }

    fn commit(
        current: &mut Disk,
        next: Disk,
        id: &str,
        path: &Path,
        online: &presence::Registry,
    ) -> Checked<()> {
        let bytes = serde_json::to_vec(&next).map_err(|_| unavailable())?;
        if bytes.len() > LIMIT {
            return Err(unavailable());
        }
        match Disk::load(path)? {
            None if current.profiles.is_empty() => {}
            Some(saved) if saved == *current => {}
            _ => return Err(unavailable()),
        }
        crate::atomic_snapshot::replace(path, &bytes).map_err(|_| unavailable())?;
        // Publish only after the atomic write, while still holding the
        // transaction lock. No false events on conflict or no-op.
        let before = current.profiles.get(id).map(|p| &p.prefs);
        let after = &next.profiles[id].prefs;
        let mut changed = after
            .iter()
            .filter(|(k, v)| before.and_then(|prefs| prefs.get(*k)) != Some(*v))
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>();
        if let Some(old) = before {
            changed.extend(
                old.keys()
                    .filter(|k| !after.contains_key(*k))
                    .map(String::as_str),
            );
        }
        changed.sort_unstable();
        online.preferences_changed(id, changed);
        *current = next;
        Ok(())
    }

    pub(super) async fn pin_view(&self, principal: &Principal) -> session_pins::View {
        let disk = self.state.lock().await;
        let id = disk.identity(principal);
        let raw = disk
            .profiles
            .get(&id)
            .and_then(|p| p.prefs.get(session_pins::PREFERENCE));
        match raw {
            Some(Value::Array(v)) => session_pins::View::personal(v),
            None => session_pins::View::personal(&[]),
            Some(_) => session_pins::View::Hidden,
        }
    }

    // This is intentionally separate from a shared session patch. Hold
    // the profile transaction and the current rows through the atomic
    // profile replacement. No session write or roster broadcast occurs.
    pub(crate) async fn patch_pins<G: Send + 'static>(
        &self,
        rpc: Arc<RpcDispatcher>,
        req: &RpcRequestFrame,
        principal: &Principal,
        authority: impl FnOnce() -> Option<G> + Send + 'static,
    ) -> RpcDispatchOutcome {
        // Preserve this gateway's stricter sessions.patch/patchMany guard.
        if !principal.admin {
            return RpcDispatchOutcome::bad_request("personal pin edits require operator.admin");
        }
        let mutation = match session_pins::Mutation::parse(req) {
            Ok(m) => m,
            Err(e) => return e,
        };
        if rpc.sync_session_runtime_from_config().await.is_err() {
            return unavailable();
        }
        let mut current = self.state.clone().lock_owned().await;
        let id = current.identity(principal);
        let path = self.path.clone();
        let online = self.online.clone();
        let result = tokio::task::spawn_blocking(move || -> Checked<Value> {
            // Never wait for a row or for a live policy lock while holding
            // the profile guard. A concurrent switch must retry, not commit
            // against a different session incarnation.
            let _runtime = rpc.sessions.runtime.try_lock().map_err(|_| unavailable())?;
            let rows = rpc.sessions.entries.try_lock().map_err(|_| unavailable())?;
            let _current = authority().ok_or_else(unavailable)?;
            let (keys, response) = mutation.select(&rows)?;
            if keys.is_empty() {
                return Ok(response);
            }
            let raw = current
                .profiles
                .get(&id)
                .and_then(|p| p.prefs.get(session_pins::PREFERENCE));
            let entries = raw
                .map(|v| v.as_array().map(Vec::as_slice).ok_or_else(invalid))
                .transpose()?;
            if entries.is_none() && !mutation.pinned {
                return Ok(response);
            }
            let updated = session_pins::edit(entries, &keys, mutation.pinned);
            if entries.is_some_and(|v| v == updated.as_slice()) {
                return Ok(response);
            }
            let mut next = current.clone();
            let profile = next.profiles.entry(id.clone()).or_insert_with(Profile::new);
            profile
                .prefs
                .insert(session_pins::PREFERENCE.into(), Value::Array(updated));
            if !next.valid() {
                return Err(invalid());
            }
            Self::commit(&mut current, next, &id, &path, &online)?;
            Ok(response)
        })
        .await;
        match result {
            Ok(Ok(v)) => RpcDispatchOutcome::Handled(v),
            Ok(Err(e)) => e,
            Err(_) => unavailable(),
        }
    }

    async fn execute(&self, principal: &Principal, action: Action) -> Checked<Value> {
        let mut current = self.state.clone().lock_owned().await;
        let id = current.identity(principal);
        let mut next = current.clone();
        if next.profiles.len() >= 64 && !next.profiles.contains_key(&id) {
            return Err(unavailable());
        }
        next.profiles.entry(id.clone()).or_insert_with(Profile::new);
        let response = action.perform(&mut next, &id, principal)?;
        if *current != next {
            if !next.valid() {
                return Err(invalid());
            }
            let online = self.online.clone();
            let path = self.path.clone();
            tokio::task::spawn_blocking(move || {
                Self::commit(&mut current, next, &id, &path, &online)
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
    Library(library::Request),
    Theme(themes::Request),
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
            m if m.starts_with("themes.") => Self::Theme(themes::Request::parse(m, p)?),
            m if m.starts_with("skills.library.") => Self::Library(library::Request::parse(m, p)?),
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
                    let mut values: Entries =
                        serde_json::from_value(input.clone()).map_err(|_| invalid())?;
                    if values.len() > 32
                        || values.iter().any(|(key, value)| !valid_pref(key, value))
                    {
                        return Err(invalid());
                    }
                    canonical_visibility(&mut values);
                    Ok(values)
                };
                let mut changed = entries(&p["entries"])?;
                for (key, value) in &mut changed {
                    themes::normalize_pref(key, value)?;
                }
                if changed
                    .keys()
                    .any(|key| matches!(key.as_str(), DISMISS | "git.coauthor.organization"))
                {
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

    fn perform(self, disk: &mut Disk, id: &str, actor: &Principal) -> Checked<Value> {
        let admin = actor.admin;
        if let Self::List = self {
            let profiles = disk
                .profiles
                .iter()
                .filter(|(key, _)| admin || key.as_str() == id)
                .map(|(key, profile)| profile.public(key))
                .collect::<Vec<_>>();
            return Ok(json!({"profiles":profiles}));
        }
        if let Self::Library(library::Request::Upload(input)) = self {
            return library::upload(disk, id, actor, input);
        }
        let profile = disk.profiles.get_mut(id).ok_or_else(unavailable)?;
        let now = now_ms().max(profile.updated_at);
        Ok(match self {
            Self::Theme(request) => request.run(&mut profile.prefs, actor.writer || admin)?,
            Self::Library(request) => request.run(profile, id, actor.writer || admin)?,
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
                if !actor.writer && !admin && values.contains_key(session_pins::PREFERENCE) {
                    return Err(RpcDispatchOutcome::bad_request(
                        "rail changes require operator.write",
                    ));
                }
                if !actor.writer && !admin && values.keys().any(|key| themes::is_appearance(key)) {
                    return Err(RpcDispatchOutcome::bad_request(
                        "appearance changes require operator.write",
                    ));
                }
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
        let name = normalize(&req.method);
        if name == "users.background.get" {
            if only(&req.params, &[]).is_err() {
                return invalid();
            }
            // Reading an unset preference must not create an empty profile,
            // allocate a file, or expose a different administrator's settings.
            let disk = store.state.lock().await;
            let preference = disk
                .profiles
                .get(&disk.identity(principal))
                .and_then(|p| p.prefs.get(BACKGROUND));
            return RpcDispatchOutcome::Handled(
                json!({"status":"ok","asset":null,"preference":preference}),
            );
        }
        if is_discovery(&name) {
            return library::discovery::read(store, principal, &name, &req.params).await;
        }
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
            writer: true,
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
    async fn only_my_current_signed_profile_can_change_its_avatar() {
        let path = file();
        let rpc = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let mut reader = device("a");
        reader.writer = false;
        let mut other = device("b");
        other.admin = true;
        let before = call(&rpc, &store, &reader, "users.self", json!({})).await;
        assert_eq!(before["profile"]["hasAvatar"], false);
        let mine = before["profile"]["id"].clone();
        let outsider = call(&rpc, &store, &other, "users.self", json!({})).await;
        let stale = Store::open(&path).unwrap();
        let png="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let request = json!({"profileId":mine,"mime":"image/png","avatarBase64":png});
        const SET: &str = "users.setAvatar";
        let prior = std::fs::read(&path).unwrap();
        assert!(matches!(
            rpc.handle_request(&frame(SET, request.clone())).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            rpc.local_profile(&frame(SET, request.clone()), Some(&store), None)
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            store.update_avatar(&request, &other, || Some(())).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            store.update_avatar(&request, &reader, || None::<()>).await,
            RpcDispatchOutcome::Error { .. }
        ));
        for rejected in [
            json!({"mime":"image/jpeg","avatarBase64":png,"profileId":mine}),
            json!({"mime":"image/png","avatarBase64":"not-an-image","profileId":mine}),
            json!({"mime":"image/png","avatarBase64":png,"profileId":outsider["profile"]["id"]}),
            json!({"mime":"image/png","avatarBase64":png,"profileId":mine,"src":"remote"}),
        ] {
            assert!(matches!(
                store.update_avatar(&rejected, &reader, || Some(())).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert_eq!(std::fs::read(&path).unwrap(), prior);
        let RpcDispatchOutcome::Handled(first) =
            store.update_avatar(&request, &reader, || Some(())).await
        else {
            panic!("local PNG refused")
        };
        assert_eq!(
            first["avatarRevision"],
            "431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460-png"
        );
        assert_eq!(first["profile"]["avatarMime"], "image/png");
        assert_eq!(first["profile"]["hasAvatar"], true);
        assert_eq!(first["profile"]["id"], mine);
        assert!(!first.to_string().contains(png));
        let saved = std::fs::read(&path).unwrap();
        assert!(
            matches!(store.update_avatar(&request,&reader,||Some(())).await,RpcDispatchOutcome::Handled(v) if v==first)
        );
        assert!(matches!(
            stale.update_avatar(&request, &reader, || Some(())).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert_eq!(saved, std::fs::read(&path).unwrap());
        let reopened = Store::open(&path).unwrap();
        let current = call(&rpc, &reopened, &reader, "users.self", json!({})).await;
        assert_eq!(current["profile"], first["profile"]);
        assert_eq!(
            call(&rpc, &reopened, &other, "users.self", json!({})).await,
            outsider
        );
        let roster = call(&rpc, &reopened, &other, "users.list", json!({})).await;
        assert!(!roster.to_string().contains(png));
        println!("local-avatar-fixture:{}", json!([first, current, roster]));
        let mut edited: Value = serde_json::from_slice(&saved).unwrap();
        edited["profiles"][mine.as_str().unwrap()]["avatar"]["revision"] = json!("invalid");
        std::fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
        assert!(Store::open(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    async fn personal_background_is_inert_private_and_revision_checked() {
        const GET: &str = "users.background.get";
        const SET: &str = "users.prefs.set";
        let path = file();
        let rpc = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let writer = device("a");
        let mut reader = device("a");
        reader.writer = false;
        let mut other = device("b");
        other.admin = true;
        let empty = json!({"status":"ok","asset":null,"preference":null});
        let first = call(&rpc, &store, &reader, GET, json!({})).await;
        assert_eq!(first, empty);
        assert!(!path.exists());
        assert!(matches!(
            rpc.local_profile(&frame(GET, json!({})), Some(&store), None)
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            rpc.handle_request(&frame(GET, json!({}))).await,
            RpcDispatchOutcome::Error { .. }
        ));
        deny(&rpc, &store, &reader, GET, json!({"profileId":"other"})).await;
        let primary = store.online(&reader, "watcher").await.unwrap();
        let visitor = store.online(&other, "outsider").await.unwrap();
        let mut notices = primary.watch_notices().unwrap();
        let outside = visitor.watch_notices().unwrap();
        let theme = json!({"source":{"kind":"theme"},"showOnNewSession":true,"showInSessions":false,
            "presentation":"full-bleed","visibility":1.0});
        let set =
            json!({"entries":{"ui.background":theme},"expectedEntries":{"ui.background":null}});
        deny(&rpc, &store, &reader, SET, set.clone()).await;
        let updated = call(&rpc, &store, &writer, SET, set.clone()).await;
        assert_eq!(updated, json!({"status":"ok"}));
        assert_eq!(
            notices.try_recv().unwrap()["payload"]["keys"],
            json!([BACKGROUND])
        );
        let saved = call(&rpc, &store, &reader, GET, json!({})).await;
        let mut normalized = theme.clone();
        normalized["visibility"] = json!(1);
        assert_eq!(
            saved,
            json!({"status":"ok","asset":null,"preference":normalized})
        );
        assert_eq!(call(&rpc, &store, &other, GET, json!({})).await, empty);
        assert_eq!(
            call(&rpc, &store, &writer, SET, set).await,
            json!({"status":"conflict"})
        );
        assert!(notices.is_empty());
        assert!(outside.is_empty());
        let disk = Store::open(&path).unwrap();
        assert_eq!(call(&rpc, &disk, &reader, GET, json!({})).await, saved);
        let none = json!({"source":{"kind":"none"},"showOnNewSession":false,"showInSessions":true,
            "presentation":"faded","visibility":0.25});
        let change =
            json!({"entries":{"ui.background":none},"expectedEntries":{"ui.background":theme}});
        assert_eq!(
            call(&rpc, &disk, &writer, SET, change).await["status"],
            "ok"
        );
        let changed = call(&rpc, &disk, &reader, GET, json!({})).await;
        assert_eq!(changed["preference"], none);
        let clear =
            json!({"entries":{"ui.background":null},"expectedEntries":{"ui.background":none}});
        deny(&rpc, &disk, &reader, SET, clear.clone()).await;
        let cleared = call(&rpc, &disk, &writer, SET, clear).await;
        assert_eq!(cleared["status"], "ok");
        let last = call(&rpc, &disk, &reader, GET, json!({})).await;
        assert_eq!(last, empty);
        println!(
            "background-local-fixture:{}",
            json!([first, updated, saved, changed, cleared, last])
        );
        println!("background-local-inputs:{}", json!([theme, none]));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn personal_background_rejects_custom_assets_and_preserves_unrelated_preferences() {
        let path = file();
        let rpc = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let user = device("a");
        let base = json!({"source":{"kind":"none"},"showOnNewSession":true,"showInSessions":false,"visibility":0});
        assert!(valid_background(&base));
        for (field, input) in [
            ("source", json!({"kind":"custom","assetId":"foreign"})),
            ("source", json!({"kind":"theme","assetId":"extra"})),
            ("source", json!({"kind":"none","url":"ignored"})),
            ("visibility", json!(1.01)),
            ("visibility", json!(-0.1)),
            ("visibility", json!("0.5")),
            ("showOnNewSession", json!(1)),
            ("showInSessions", Value::Null),
            ("presentation", Value::Null),
            ("presentation", json!("other")),
            ("style", json!("unsupported")),
        ] {
            let mut invalid = base.clone();
            invalid[field] = input;
            assert!(!valid_background(&invalid));
            deny(
                &rpc,
                &store,
                &user,
                "users.prefs.set",
                json!({"entries":{"ui.accent":"theme","ui.background":invalid}}),
            )
            .await;
        }
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn themes_and_change_notices_are_private_durable_and_transactional() {
        let path = file();
        let rpc = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let a = device("a");
        let mut outsider = device("b");
        outsider.admin = true;
        let mut reader = device("a");
        reader.writer = false;
        let primary = store.online(&a, "first").await.unwrap();
        let same = store.online(&a, "second").await.unwrap();
        let other = store.online(&outsider, "visitor").await.unwrap();
        let mut notices = primary.watch_notices().unwrap();
        let mut duplicate = same.watch_notices().unwrap();
        let private = other.watch_notices().unwrap();
        let initial = call(&rpc, &store, &reader, "themes.list", json!({})).await;
        assert_eq!(
            initial["current"],
            json!({"id":"claw","mode":"system","scope":"profile","overrides":{}})
        );
        assert_eq!(initial["themes"].as_array().unwrap().len(), 11);
        let profile = call(&rpc, &store, &a, "users.self", json!({})).await;
        let id = profile["profile"]["id"].clone();
        let start = json!({"id":"knot","mode":"light","appearance":{"accent":"#A9A9F2","fontUi":"system","fontChat":"geist"}});
        let upload = json!({"id":"night","definition":themes::sample(),"apply":true});
        for (actor, method, params) in [
            (&reader, "themes.set", start.clone()),
            (&reader, "themes.import", upload.clone()),
            (
                &reader,
                "users.prefs.set",
                json!({"entries":{"ui.theme":"dash"}}),
            ),
            (
                &a,
                "themes.import",
                json!({"id":"night","mode":"dark","definition":themes::sample()}),
            ),
            (&a, "themes.set", json!({"id":"missing"})),
            (&a, "themes.set", json!({"mode":"black"})),
            (&a, "themes.set", json!({"appearance":{"fontUi":"system"}})),
            (
                &a,
                "themes.set",
                json!({"id":"dash","appearance":{"accent":"#fff"}}),
            ),
            (
                &a,
                "users.prefs.set",
                json!({"entries":{"ui.themeDefinition.night":themes::sample()}}),
            ),
            (
                &a,
                "users.prefs.set",
                json!({"entries":{"ui.fontChat":"bad"}}),
            ),
            (
                &a,
                "themes.import",
                json!({"id":"night","definition":themes::sample(),"apply":true,"mode":"light"}),
            ),
        ] {
            assert!(
                !matches!(
                    rpc.local_profile(&frame(method, params), Some(&store), Some(actor))
                        .await,
                    RpcDispatchOutcome::Handled(_)
                ),
                "{method}"
            );
        }
        assert!(notices.is_empty());
        let saved = call(&rpc, &store, &a, "themes.set", start.clone()).await;
        let notice = notices.try_recv().unwrap();
        assert_eq!(
            *notice,
            json!({"type":"event","event":"users.prefs.changed","payload":{"profileId":id,
          "keys":["ui.accent","ui.fontChat","ui.fontUi","ui.theme","ui.themeMode"]}})
        );
        assert_eq!(duplicate.try_recv().unwrap(), notice);
        assert_eq!(
            call(&rpc, &store, &a, "themes.set", start.clone()).await,
            saved
        );
        assert!(notices.is_empty());
        let imported = call(&rpc, &store, &a, "themes.import", upload.clone()).await;
        assert_eq!(imported["current"]["effectiveMode"], "dark");
        assert_eq!(imported["current"]["mode"], "dark");
        assert_eq!(imported["theme"]["id"], "user/night");
        assert_eq!(imported["application"], "saved");
        assert_eq!(
            notices.try_recv().unwrap()["payload"]["keys"],
            json!(["ui.theme", "ui.themeDefinition.night", "ui.themeMode"])
        );
        let inspect = json!({"id":"user/night"});
        assert_eq!(
            call(&rpc, &store, &outsider, "themes.list", json!({})).await,
            initial
        );
        assert!(!matches!(
            rpc.local_profile(
                &frame("themes.get", inspect.clone()),
                Some(&store),
                Some(&outsider)
            )
            .await,
            RpcDispatchOutcome::Handled(_)
        ));
        assert!(private.is_empty());
        let conflict = call(
            &rpc,
            &store,
            &a,
            "users.prefs.set",
            json!({"entries":{"ui.theme":"miami"},"expectedEntries":{"ui.theme":"other"}}),
        )
        .await;
        assert_eq!(conflict["status"], "conflict");
        assert!(notices.is_empty());
        let reopened = Store::open(&path).unwrap();
        let inspected = call(&rpc, &reopened, &reader, "themes.get", inspect.clone()).await;
        assert_eq!(inspected["definition"], imported["definition"]);
        let full = call(&rpc, &reopened, &reader, "users.prefs.get", json!({})).await;
        assert_eq!(full["entries"]["ui.accent"], "#a9a9f2");
        let reset = json!({"id":null,"mode":null,"appearance":{"accent":null}});
        let restored = call(&rpc, &reopened, &a, "themes.set", reset.clone()).await;
        assert_eq!(restored["current"], initial["current"]);
        assert!(!matches!(
            rpc.local_profile(
                &frame("themes.set", json!({"id":"rose"})),
                Some(&store),
                Some(&a)
            )
            .await,
            RpcDispatchOutcome::Handled(_)
        ));
        assert!(notices.is_empty()); // Disk changed, commit failed: no event.
        println!("theme-prefs-fixture:{}", json!([notice["payload"], full]));
        println!(
            "themes-fixture:{}",
            json!({"requests":[{},start,upload,inspect,reset],"results":[initial,saved,imported,inspected,restored]})
        );
        std::fs::remove_file(path).unwrap();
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

    const UPLOAD: &str = "skills.library.upload";
    const ARCHIVE: &str = include_str!("../../tests/parity/field-notes.zip.base64");

    #[tokio::test]
    async fn archive_upload_restarts_per_device_replays_commit_and_never_overwrites() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let path = file();
        let rpc = RpcDispatcher::new();
        let owner = device("a");
        let stranger = Principal {
            admin: true,
            ..device("b")
        };
        let reader = Principal {
            writer: false,
            ..device("a")
        };
        // Independent Python zipfile fixture: stored SKILL.md plus a
        // deflated UTF-8 reference, regular non-executable files.
        let data = STANDARD.decode(ARCHIVE.trim()).unwrap();
        let header = json!({"action":"begin","slug":"field-notes","sizeBytes":data.len(),"sha256":digest(&data)});
        let store = Store::open(&path).unwrap();
        deny(&rpc, &store, &reader, UPLOAD, header.clone()).await;
        let opened = call(&rpc, &store, &owner, UPLOAD, header.clone()).await;
        let id = opened["uploadId"].clone();
        assert_eq!(opened["offset"], 0);
        assert_eq!(opened["maxChunkBytes"], 262144);
        let commit = json!({"action":"commit","uploadId":id});
        let chunk = |i: usize, b: &[u8]| json!({"action":"chunk","uploadId":id,"offset":i,"data":STANDARD.encode(b)});
        let first = chunk(0, &data[..43]);
        deny(&rpc, &store, &stranger, UPLOAD, first.clone()).await;
        deny(&rpc, &store, &reader, UPLOAD, first.clone()).await;
        deny(&rpc, &store, &owner, UPLOAD, chunk(1, &data)).await;
        deny(&rpc, &store, &owner, UPLOAD, chunk(0, &[])).await;
        deny(&rpc, &store, &owner, UPLOAD, chunk(0, &vec![0; 262145])).await;
        for bad in ["YWJj=", "YQ", "YQ==\n", "YQ== ", "!!!!"] {
            deny(
                &rpc,
                &store,
                &owner,
                UPLOAD,
                json!({"action":"chunk","uploadId":id,"offset":0,"data":bad}),
            )
            .await;
        }
        let written = call(&rpc, &store, &owner, UPLOAD, first.clone()).await;
        assert_eq!(written["offset"], 43);
        deny(&rpc, &store, &owner, UPLOAD, first.clone()).await;
        deny(&rpc, &store, &owner, UPLOAD, commit.clone()).await;
        drop(store);
        let store = Store::open(&path).unwrap();
        let last = chunk(43, &data[43..]);
        let finished = call(&rpc, &store, &owner, UPLOAD, last.clone()).await;
        assert_eq!(finished["offset"], data.len());
        deny(&rpc, &store, &stranger, UPLOAD, commit.clone()).await;
        deny(&rpc, &store, &reader, UPLOAD, commit.clone()).await;
        let receipt = call(&rpc, &store, &owner, UPLOAD, commit.clone()).await;
        assert_eq!(receipt["state"], "published");
        assert_eq!(receipt["target"], "personal");
        let q = json!({"skillId":receipt["entry"]["skillId"]});
        let tree = call(&rpc, &store, &owner, READ, q.clone()).await;
        assert_eq!(tree["entry"]["slug"], "field-notes");
        assert!(tree["content"].as_str().unwrap().ends_with("Demo ☄\n"));
        assert_eq!(tree["files"][0]["content"], "A small reference.\n");
        assert_eq!(tree["files"][0]["executable"], false);
        deny(&rpc, &store, &stranger, READ, q.clone()).await;
        drop(store);
        let store = Store::open(&path).unwrap();
        let replay = call(&rpc, &store, &owner, UPLOAD, commit.clone()).await;
        assert_eq!(replay["state"], "unchanged");
        assert_eq!(replay["entry"], receipt["entry"]);
        deny(&rpc, &store, &owner, UPLOAD, first.clone()).await;
        // An independent import with a colliding slug is not a silent edit.
        let other = call(&rpc, &store, &owner, UPLOAD, header.clone()).await;
        let mut duplicate = chunk(0, &data);
        duplicate["uploadId"] = other["uploadId"].clone();
        call(&rpc, &store, &owner, UPLOAD, duplicate).await;
        deny(
            &rpc,
            &store,
            &owner,
            UPLOAD,
            json!({"action":"commit","uploadId":other["uploadId"]}),
        )
        .await;
        assert_eq!(call(&rpc, &store, &owner, READ, q).await, tree);
        println!(
            "upload-fixture:{}",
            json!({"requests":[header,first,last,commit],"read":tree})
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn upload_limits_and_digest_fail_without_publishing() {
        let path = file();
        let rpc = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let a = device("a");
        let b = device("b");
        let c = device("c");
        let mut header =
            json!({"action":"begin","slug":"field-notes","sizeBytes":3,"sha256":"0".repeat(64)});
        let begin = call(&rpc, &store, &a, UPLOAD, header.clone()).await;
        let id = &begin["uploadId"];
        call(
            &rpc,
            &store,
            &a,
            UPLOAD,
            json!({"action":"chunk","data":"YWJj","offset":0,"uploadId":id}),
        )
        .await;
        deny(
            &rpc,
            &store,
            &a,
            UPLOAD,
            json!({"action":"commit","uploadId":id}),
        )
        .await;
        assert_eq!(
            call(&rpc, &store, &a, LIST, json!({})).await["entries"],
            json!([])
        );
        for _ in 1..16 {
            call(&rpc, &store, &a, UPLOAD, header.clone()).await;
        }
        deny(&rpc, &store, &a, UPLOAD, header.clone()).await;
        for _ in 0..16 {
            call(&rpc, &store, &b, UPLOAD, header.clone()).await;
        }
        deny(&rpc, &store, &c, UPLOAD, header.clone()).await;
        for size in [0, 524_289] {
            header["sizeBytes"] = json!(size);
            deny(&rpc, &store, &c, UPLOAD, header.clone()).await;
        }
        std::fs::remove_file(path).unwrap();
    }

    const SAVE: &str = "skills.library.save";
    const LIST: &str = "skills.library.list";
    const READ: &str = "skills.library.read";
    const CHANGE: &str = "skills.library.mutate";
    fn create() -> Value {
        json!({"expectedRevision":null,"slug":"quick-note",
            "content":"---\nname: quick-note\ndescription: Separate a note\n---\nAn example. ☄\n",
            "files":[{"path":"references/z.md","content":"second"},{"path":"references/a.txt","content":"résumé"}]})
    }
    async fn deny(r: &RpcDispatcher, s: &Store, a: &Principal, m: &str, p: Value) {
        assert!(matches!(
            r.local_profile(&frame(m, p), Some(s), Some(a)).await,
            RpcDispatchOutcome::Error { .. }
        ));
    }

    #[tokio::test]
    async fn discovery_is_read_only_and_private_even_for_an_administrator() {
        let path = file();
        let rpc = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let mut a = device("a");
        let mut other = device("b");
        other.admin = true;
        let query = "skills.search";
        let list = "skills.categories";
        let detail = "skills.detail";
        let file_get = "skills.files.get";
        let card = "skills.skillCard";
        let empty = call(&rpc, &store, &a, query, json!({})).await;
        assert_eq!(empty["results"], json!([]));
        assert!(!path.exists());
        let mut first = create();
        first["files"] = json!([{"path":"references/skill-card.md","content":"Café ☕"}]);
        let saved = call(&rpc, &store, &a, SAVE, first).await;
        let second = json!({"expectedRevision":null,"slug":"alpha",
            "content":"---\nname: alpha\ndescription: A simple example\n---\nMore."});
        call(&rpc, &store, &a, SAVE, second).await;
        let before = std::fs::read(&path).unwrap();
        a.writer = false;
        let categories = call(&rpc, &store, &a, list, json!({})).await;
        let page = call(
            &rpc,
            &store,
            &a,
            query,
            json!({"category":"personal","limit":1}),
        )
        .await;
        assert_eq!(page["results"][0]["slug"], "alpha");
        let next = json!({"category":"personal","cursor":page["nextCursor"]});
        let rest = call(&rpc, &store, &a, query, next.clone()).await;
        assert_eq!(rest["results"][0]["slug"], "quick-note");
        assert!(rest.get("nextCursor").is_none());
        let matched = call(&rpc, &store, &a, query, json!({"query":"SEPARATE"})).await;
        assert_eq!(matched["results"].as_array().unwrap().len(), 1);
        let reference = matched["results"][0]["installRef"].as_str().unwrap();
        let version = saved["entry"]["revision"].as_str().unwrap();
        assert!(reference.contains(version));
        assert!(!matched.to_string().contains("An example."));
        let crumb = json!({"slug":reference,"version":version});
        let selected = call(&rpc, &store, &a, detail, crumb.clone()).await;
        assert_eq!(selected["security"]["status"], "unavailable");
        assert_eq!(selected["card"]["content"], "Café ☕");
        assert_eq!(selected["registry"], "local-library");
        let file_params = json!({"agentId":"main","path":format!("{reference}/SKILL.md")});
        let full = call(&rpc, &store, &a, file_get, file_params.clone()).await;
        assert_eq!(full["content"], create()["content"]);
        let card_params = json!({"skillKey":reference});
        let preview = call(&rpc, &store, &a, card, card_params.clone()).await;
        assert_eq!(preview["sizeBytes"], "Café ☕".len());
        assert_eq!(preview["content"], "Café ☕");
        let other_list = call(&rpc, &store, &other, query, json!({})).await;
        assert_eq!(other_list["results"], json!([]));
        for (method, params) in [
            (query, next.clone()),
            (detail, crumb.clone()),
            (file_get, file_params.clone()),
            (card, card_params.clone()),
        ] {
            deny(&rpc, &store, &other, method, params).await;
            assert!(matches!(
                rpc.local_profile(&frame(method, json!({})), Some(&store), None)
                    .await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        for (method, params) in [
            (list, json!({"remote":true})),
            (query, json!({"limit":0})),
            (query, json!({"query":null})),
            (query, json!({"cursor":page["nextCursor"],"query":"quick"})),
            (query, json!({"cursor":page["nextCursor"]})),
            (query, json!({"category":"a/b"})),
            (query, json!({"limit":101})),
            (query, json!({"query":"x".repeat(1025)})),
            (detail, json!({"slug":"remote:quick-note"})),
            (detail, json!({"slug":"alpha","version":version})),
            (card, json!({"skillKey":"alpha"})),
            (card, json!({"skillKey":reference,"agentId":"other"})),
            (file_get, json!({"path":"C:\\SKILL.md"})),
            (file_get, json!({"path":"alpha/SKILL.md"})),
            (file_get, json!({"path":format!("{reference}/../SKILL.md")})),
            (
                file_get,
                json!({"path":format!("{reference}/SKILL.md"),"agentId":"other"}),
            ),
        ] {
            deny(&rpc, &store, &a, method, params).await;
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(matches!(
            rpc.handle_request(&frame(
                "skills.install",
                json!({
                    "name":reference,"installId":"dry"
                })
            ))
            .await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        println!(
            "personal-skill-proof:{}",
            json!([categories, empty, page, rest, matched, selected, full, preview])
        );
        a.writer = true;
        let updated = json!({"skillId":saved["entry"]["skillId"],"expectedRevision":version,
            "slug":"quick-note","content":"---\nname: quick-note\ndescription: Replacement note\n---\nChanged."});
        call(&rpc, &store, &a, SAVE, updated).await;
        for (method, params) in [
            (query, next),
            (detail, crumb),
            (file_get, file_params),
            (card, card_params),
        ] {
            deny(&rpc, &store, &a, method, params).await;
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn personal_library_round_trip_history_restore_disable_and_remove() {
        let path = file();
        let r = RpcDispatcher::new();
        let store = Store::open(&path).unwrap();
        let a = device("e");
        let readonly = Principal {
            writer: false,
            ..device("e")
        };
        let admin = Principal {
            admin: true,
            ..device("1")
        };
        deny(&r, &store, &readonly, SAVE, create()).await;
        let saved = call(&r, &store, &a, SAVE, create()).await;
        let id = &saved["entry"]["skillId"];
        let rev = &saved["entry"]["revision"];
        assert_eq!(saved["state"], "published");
        assert_eq!(saved["entry"]["canEdit"], true);
        assert_eq!(saved["entry"]["shared"], false);
        assert!(saved["entry"]["name"]
            .as_str()
            .unwrap()
            .starts_with("s_quick_not_"));
        let q = json!({"skillId":id});
        deny(&r, &store, &a, SAVE, create()).await;
        deny(&r, &store, &admin, READ, q.clone()).await;
        assert_eq!(
            call(&r, &store, &admin, LIST, json!({})).await["entries"],
            json!([])
        );
        assert_eq!(
            call(&r, &store, &a, LIST, json!({"scope":"team"})).await["entries"],
            json!([])
        );
        let listed = call(&r, &store, &readonly, LIST, json!({"scope":"mine"})).await;
        assert_eq!(listed["entries"][0]["canEdit"], false);
        assert_eq!(listed["entries"][0]["revision"], *rev);
        assert!(!listed.to_string().contains("résumé"));
        let mut update = create();
        update["skillId"] = id.clone();
        update["expectedRevision"] = rev.clone();
        assert_eq!(
            call(&r, &store, &a, SAVE, update.clone()).await["state"],
            "unchanged"
        );
        update["content"] = json!("---\nname: quick-note\ndescription: New text\n---\nnew");
        update["files"] = json!([]);
        update["retainFiles"] = json!(["references/a.txt"]);
        let edit = call(&r, &store, &a, SAVE, update.clone()).await;
        let second = &edit["entry"]["revision"];
        assert_ne!(rev, second);
        deny(&r, &store, &a, SAVE, update.clone()).await;
        let old = json!({"skillId":id,"revision":rev});
        let previous = call(&r, &store, &a, READ, old.clone()).await;
        assert_eq!(previous["content"], create()["content"]);
        assert_eq!(previous["files"].as_array().unwrap().len(), 2);
        assert_eq!(previous["entry"]["description"], "Separate a note");
        let store = Store::open(&path).unwrap();
        let loaded = call(&r, &store, &a, READ, q.clone()).await;
        assert_eq!(loaded["files"].as_array().unwrap().len(), 1);
        assert_eq!(loaded["files"][0]["content"], "résumé");
        assert_eq!(loaded["revisions"].as_array().unwrap().len(), 2);
        let rollback =
            json!({"skillId":id,"action":"rollback","expectedRevision":second,"revision":rev});
        let reverted = call(&r, &store, &a, CHANGE, rollback.clone()).await;
        assert_eq!(reverted["entry"]["revision"], *rev);
        deny(&r, &store, &a, CHANGE, rollback.clone()).await;
        let mut op = json!({"skillId":id,"expectedRevision":rev,"action":"disable"});
        assert_eq!(
            call(&r, &store, &a, CHANGE, op.clone()).await["entry"]["enabled"],
            false
        );
        op["action"] = json!("enable");
        assert_eq!(
            call(&r, &store, &a, CHANGE, op.clone()).await["entry"]["enabled"],
            true
        );
        op["action"] = json!("remove");
        deny(&r, &store, &readonly, CHANGE, op.clone()).await;
        let removed = call(&r, &store, &a, CHANGE, op.clone()).await;
        assert_eq!(removed["state"], "removed");
        deny(&r, &store, &a, READ, old.clone()).await;
        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(!disk.contains("résumé"));
        assert!(Store::open(&path).is_ok());
        println!(
            "library-fixture:{}",
            json!({"requests":[create(),{"scope":"mine"},update,old,rollback,op],"reads":[previous,loaded]})
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn private_skill_rejects_unsupported_inputs_and_corrupted_revision() {
        let path = file();
        let store = Store::open(&path).unwrap();
        let r = RpcDispatcher::new();
        let a = device("a");
        for field in [
            json!({"slug":"bad/slug"}),
            json!({"content":"no metadata"}),
            json!({"content":"---\nname: quick-note\ndescription: text\nrun: bad\n---"}),
            json!({"files":[{"path":"references/con.txt","content":"x"}]}),
            json!({"files":[{"path":"references/link.md","content":"x","executable":true}]}),
            json!({"files":[{"path":"references/x.md","content":"x","encoding":"base64"}]}),
            json!({"files":[{"path":"references/x.md","content":"x".repeat(8193)}]}),
            json!({"files":[{"path":"../x","content":"x"}]}),
            json!({"files":[{"path":"references/a.md","content":"1"},{"path":"references/a.md","content":"2"}]}),
            json!({"retainFiles":["references/absent.md"]}),
            json!({"expectedRevision":"1".repeat(64)}),
            json!({"ownerProfileId":"f".repeat(64)}),
        ] {
            let mut p = create();
            p.as_object_mut()
                .unwrap()
                .extend(field.as_object().unwrap().clone());
            deny(&r, &store, &a, SAVE, p).await;
        }
        deny(&r, &store, &a, LIST, json!({"sessionKey":"main"})).await;
        assert!(!path.exists());
        let saved = call(&r, &store, &a, SAVE, create()).await;
        let id = &saved["entry"]["skillId"];
        let rev = &saved["entry"]["revision"];
        for action in ["share", "transfer", "rollback", "attach"] {
            deny(
                &r,
                &store,
                &a,
                CHANGE,
                json!({"skillId":id,"expectedRevision":rev,"action":action}),
            )
            .await;
        }
        let mut edit = create();
        edit["skillId"] = id.clone();
        edit["expectedRevision"] = rev.clone();
        edit["retainFiles"] = json!(["references/a.txt"]);
        deny(&r, &store, &a, SAVE, edit).await;
        let log = std::fs::read_to_string(&path).unwrap();
        let tampered = log.replace("An example.", "A change.");
        assert_ne!(log, tampered);
        std::fs::write(&path, tampered).unwrap();
        assert!(Store::open(&path).is_err());
        deny(
            &r,
            &store,
            &a,
            CHANGE,
            json!({"skillId":id,"expectedRevision":rev,"action":"remove"}),
        )
        .await;
        std::fs::remove_file(path).unwrap();
    }
}
