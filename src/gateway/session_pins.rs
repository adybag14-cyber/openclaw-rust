//! Rendering and preference edits for a capability-aware session sidebar.
//! Neither transport scopes nor a caller-supplied profile ID identify an
//! owner. The v4 connection supplies the verified profile (or Hidden).
use super::*;

pub(crate) const CAPABILITY: &str = "personal-session-pins";
pub(super) const PREFERENCE: &str = "ui.railShortcuts";

fn reference(entry: &Value) -> Option<&str> {
    let key = entry
        .as_str()?
        .strip_prefix("session:")?
        .trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    (!key.is_empty()).then_some(key)
}

fn order(entries: &[Value]) -> Vec<&str> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .filter_map(reference)
        .filter(|key| seen.insert(*key))
        .collect()
}

pub(super) fn edit(entries: Option<&[Value]>, keys: &[String], pinned: bool) -> Vec<Value> {
    // Keep rail shortcuts ("session-rail:...") separate. Preserve non-pin
    // entries exactly; appending a pin does not move existing entries.
    let default = [
        json!("route:cron"),
        json!("route:plugins"),
        json!("route:usage"),
    ];
    let entries = entries.unwrap_or(&default);
    if pinned {
        let mut present: HashSet<&str> = order(entries).into_iter().collect();
        let mut result = entries.to_vec();
        for key in keys {
            if present.insert(key) {
                result.push(json!(format!("session:{key}")));
            }
        }
        result
    } else {
        let remove: HashSet<&str> = keys.iter().map(String::as_str).collect();
        entries
            .iter()
            .filter(|value| reference(value).is_none_or(|key| !remove.contains(key)))
            .cloned()
            .collect()
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    Legacy,
    Hidden,
    Profile(HashMap<String, u64>),
}

impl View {
    pub(super) fn personal(entries: &[Value]) -> Self {
        let keys = order(entries);
        let n = keys.len();
        Self::Profile(
            keys.into_iter()
                .enumerate()
                .map(|(index, key)| (key.to_owned(), (n - index) as u64))
                .collect(),
        )
    }

    pub(super) fn may_filter(&self) -> bool {
        !matches!(self, Self::Hidden)
    }

    // Use the same timestamp for rank, filtering and fields. An archived
    // or snoozed item stays on the rail, but loses its effective pin until
    // it is active again. A raw preference cannot promote a subagent.
    pub(super) fn rank(&self, entry: &SessionEntry, now: u64) -> u64 {
        match self {
            Self::Legacy => entry.sidebar.shared_pin(),
            Self::Profile(keys)
                if !entry.sidebar.archived()
                    && !entry.sidebar.snoozed(now)
                    && root_conversation(entry) =>
            {
                keys.get(&entry.key).copied().unwrap_or_default()
            }
            Self::Hidden | Self::Profile(_) => 0,
        }
    }

    pub(super) fn present(&self, rank: u64, row: &mut Value) {
        let Some(object) = row.as_object_mut() else {
            return;
        };
        match self {
            Self::Legacy => return,
            Self::Hidden => {
                object.remove("pinned");
            }
            Self::Profile(_) => {
                object.insert("pinned".to_owned(), json!(rank > 0));
            }
        }
        object.remove("pinnedAt");
    }
}

pub(crate) fn edits(method: &str, params: &Value) -> bool {
    match method {
        "sessions.patch" => params.get("pinned").is_some(),
        "sessions.patchmany" => params["patch"].get("pinned").is_some(),
        _ => false,
    }
}

impl View {
    /// A capability or rail-order change invalidates the entire scoped response.
    /// Keep even count and truncation metadata out of the retry response.
    pub(crate) fn validate_search_page(
        &self,
        current: Self,
        page: RpcDispatchOutcome,
    ) -> RpcDispatchOutcome {
        if self == &current {
            page
        } else {
            RpcDispatchOutcome::Error {
                code: 409,
                message: "session scope changed; retry search".into(),
                details: None,
            }
        }
    }

    pub(crate) async fn for_client(
        store: Option<&local_profiles::Store>,
        principal: Option<&session_feedback::Principal>,
        control_read_only: bool,
        params: &Value,
    ) -> Self {
        let device_local = control_read_only
            && params.get("pinned").is_none()
            && matches!(params["rowMode"].as_str(), Some("compact" | "sidebar"));
        match (store, principal) {
            (Some(store), Some(principal)) if !device_local => store.pin_view(principal).await,
            _ => Self::Hidden,
        }
    }

    pub(crate) async fn project_result(
        &self,
        rpc: &RpcDispatcher,
        method: &str,
        result: &mut Value,
    ) {
        let field = match method {
            "sessions.describe" => "session",
            // A create retry can return an existing row, including its
            // legacy pin, long after the original request completed.
            "sessions.patch" | "sessions.create" => "entry",
            _ => return,
        };
        let Some(row) = result.get_mut(field) else {
            return;
        };
        let Some(key) = row["key"].as_str() else {
            return;
        };
        let rank = if matches!(self, Self::Profile(_)) {
            // Shared projections deliberately omit the parent relation.
            // Recheck the live incarnation, not a caller-supplied object.
            let entries = rpc.sessions.entries.lock().await;
            let Some(entry) = entries.get(key).filter(|entry| {
                row["sessionId"] == entry.session_id && row["updatedAt"] == entry.updated_at_ms
            }) else {
                Self::Hidden.present(0, row);
                return;
            };
            self.rank(entry, now_ms())
        } else {
            0
        };
        self.present(rank, row);
    }
}

fn root_conversation(row: &SessionEntry) -> bool {
    row.spawned_by
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
        && !is_subagent_session_key(&row.key)
}

type Checked<T> = Result<T, RpcDispatchOutcome>;
fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("use a separate personal pin edit with supported local targets")
}

struct Target {
    source: session_batch::Target,
    key: String,
    agent: Option<String>,
    archived: Option<bool>,
    root: Option<bool>,
}

impl Target {
    fn parse(mut raw: Value) -> Checked<Self> {
        let obj = raw.as_object_mut().ok_or_else(invalid)?;
        if obj.contains_key("expectedMarkedUnreadAt") {
            return Err(invalid());
        }
        let mut take = |k: &str| {
            obj.remove(k)
                .map(|v| v.as_bool().ok_or_else(invalid))
                .transpose()
        };
        let archived = take("expectedArchived")?;
        let root = take("expectedSidebarRoot")?;
        let source = session_batch::Target::parse(&raw).map_err(|_| invalid())?;
        Ok(Self {
            source,
            archived,
            root,
            key: raw["key"].as_str().ok_or_else(invalid)?.to_owned(),
            agent: raw["agentId"].as_str().map(str::to_owned),
        })
    }

    fn eligible(&self, row: &SessionEntry, pinned: bool, now: u64) -> bool {
        let root = root_conversation(row);
        self.source.matches(row)
            && session_ops::local_key(&row.key, DEFAULT_AGENT_ID)
            && row
                .agent_id
                .as_deref()
                .is_none_or(|a| a.eq_ignore_ascii_case(DEFAULT_AGENT_ID))
            && self.root.is_none_or(|expected| expected == root)
            && self
                .archived
                .is_none_or(|expected| expected == row.sidebar.archived())
            && (!pinned || root && !row.sidebar.archived() && !row.sidebar.snoozed(now))
    }
}

pub(super) struct Mutation {
    single: bool,
    targets: Vec<Target>,
    pub(super) pinned: bool,
}

impl Mutation {
    pub(super) fn parse(req: &RpcRequestFrame) -> Checked<Self> {
        let p = &req.params;
        let method = normalize(&req.method);
        if !bounded_text_mutation(p) || !edits(&method, p) {
            return Err(invalid());
        }
        let single = method == "sessions.patch";
        let (targets, pinned) = if single {
            let mut raw = p.clone();
            let pin = raw
                .as_object_mut()
                .and_then(|o| o.remove("pinned"))
                .and_then(|v| v.as_bool())
                .ok_or_else(invalid)?;
            (vec![raw], pin)
        } else {
            if p.as_object().is_none_or(|o| o.len() != 2)
                || p["patch"].as_object().is_none_or(|o| o.len() != 1)
            {
                return Err(invalid());
            }
            let pin = p["patch"]["pinned"].as_bool().ok_or_else(invalid)?;
            let targets = p["targets"]
                .as_array()
                .filter(|v| (1..=100).contains(&v.len()))
                .ok_or_else(invalid)?;
            (targets.clone(), pin)
        };
        let targets = targets
            .into_iter()
            .map(Target::parse)
            .collect::<Checked<Vec<_>>>()?;
        let mut seen = HashSet::new();
        if targets.iter().any(|t| !seen.insert(&t.source.key)) {
            return Err(RpcDispatchOutcome::bad_request(
                "duplicate personal pin target",
            ));
        }
        Ok(Self {
            single,
            targets,
            pinned,
        })
    }

    pub(super) fn select(
        &self,
        rows: &HashMap<String, SessionEntry>,
    ) -> Checked<(Vec<String>, Value)> {
        let now = now_ms();
        let mut selected = Vec::new();
        let mut outcomes = Vec::new();
        let missing = "session missing, changed or ineligible; refresh before pinning";
        for target in &self.targets {
            let row = rows
                .get(&target.source.key)
                .filter(|row| target.eligible(row, self.pinned, now));
            if let Some(row) = row {
                selected.push(row.key.clone());
                if self.single {
                    return Ok((
                        selected,
                        json!({
                            "ok":true,"key":row.key,"path":SESSION_STORE_PATH,
                            "entry":{"sessionId":row.session_id,"updatedAt":row.updated_at_ms,"pinned":self.pinned}
                        }),
                    ));
                }
            } else if self.single {
                return Err(RpcDispatchOutcome::bad_request(missing));
            }
            let mut result = json!({"key":target.key,"ok":row.is_some()});
            if let Some(agent) = &target.agent {
                result["agentId"] = json!(agent);
            }
            if row.is_none() {
                result["error"] = json!({"code":"INVALID_REQUEST","message":missing});
            }
            outcomes.push(result);
        }
        Ok((selected, json!({"outcomes":outcomes})))
    }
}

#[cfg(test)]
mod tests;
