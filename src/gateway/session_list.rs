//! Public v4 session rows: no credential hints, routing addresses or
//! authorization state. Revision hashes cover the projected page only.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filter {
    source: Option<String>,
    row_mode: Option<String>,
    if_rows_revision: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
    active_minutes: Option<u64>,
    #[serde(default)]
    snoozed_only: bool,
    sort_by: Option<String>,
    label: Option<String>,
    group: Option<String>,
    agent_id: Option<String>,
    spawned_by: Option<String>,
    search: Option<String>,
    include_global: Option<bool>,
    include_unknown: Option<bool>,
    #[serde(default)]
    include_derived_titles: bool,
    #[serde(default)]
    include_last_message: bool,
    #[serde(default)]
    exclude_subagents: bool,
    #[serde(default)]
    exclude_cron: bool,
    #[serde(default)]
    exclude_system: bool,
    #[serde(default)]
    search_titles_only: bool,
    #[serde(default)]
    archived: Value,
}

fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("unsupported session list filter or invalid page")
}

impl Filter {
    fn validate(&self) -> bool {
        matches!(
            self.source.as_deref(),
            None | Some(
                "sidebar"
                    | "dashboard"
                    | "activity"
                    | "sessions-page"
                    | "chat-pane"
                    | "agent-roster"
                    | "command-palette"
                    | "skill-workshop"
                    | "workboard-lifecycle"
                    | "sessions-search"
            )
        ) && matches!(
            self.row_mode.as_deref(),
            None | Some("sidebar" | "compact" | "dashboard")
        ) && matches!(self.sort_by.as_deref(), None | Some("updatedAt"))
            && self.if_rows_revision.as_ref().is_none_or(|r| r.len() <= 64)
            && self.limit != Some(0)
            && self.active_minutes != Some(0)
            && self.agent_id.as_ref().is_none_or(|a| is_valid_agent_id(a))
            && self.search.as_ref().is_none_or(|s| s.len() <= 4096)
            && self
                .label
                .as_ref()
                .is_none_or(|s| session_groups::name(s).is_ok())
            && self
                .group
                .as_ref()
                .is_none_or(|s| s.is_empty() || session_groups::name(s).is_ok())
            && self
                .spawned_by
                .as_ref()
                .is_none_or(|s| !s.trim().is_empty())
            && (self.archived.is_null() || self.archived.is_boolean() || self.archived == "all")
    }

    fn includes(&self, e: &SessionEntry, now: u64, query: &str) -> bool {
        if self.snoozed_only != e.sidebar.snoozed(now)
            || self.archived == true
            || self.include_global == Some(false) && is_global_session(e)
            || self.include_unknown == Some(false) && e.kind == SessionKind::Other
            || self.exclude_subagents && is_subagent_session_key(&e.key)
            || self.exclude_cron && e.kind == SessionKind::Cron
            || self.exclude_system && matches!(e.kind, SessionKind::Hook | SessionKind::Node)
            || self
                .active_minutes
                .is_some_and(|n| now.saturating_sub(e.updated_at_ms) > n.saturating_mul(60_000))
            || self.agent_id.as_ref().is_some_and(|a| {
                !e.agent_id
                    .as_ref()
                    .is_some_and(|id| id.eq_ignore_ascii_case(a))
            })
            || self
                .label
                .as_ref()
                .is_some_and(|n| e.label.as_ref() != Some(n))
            || self
                .group
                .as_deref()
                .is_some_and(|g| e.category.as_deref().unwrap_or_default() != g)
            || self
                .spawned_by
                .as_ref()
                .is_some_and(|parent| e.spawned_by.as_ref() != Some(parent))
        {
            return false;
        }
        query.is_empty()
            || (!self.search_titles_only && e.key.to_lowercase().contains(query))
            || [e.presentation_name.as_ref(), e.label.as_ref()]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(query))
            || e.history
                .iter()
                .filter(|event| event.kind == SessionHistoryKind::Send)
                .filter_map(|event| event.text.as_deref())
                .next()
                .is_some_and(|s| s.to_lowercase().contains(query))
    }
}

impl RpcDispatcher {
    pub(crate) async fn list_v4(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let filter = match self.session_params::<Filter>(req).await {
            Ok(input) if input.validate() => input,
            Ok(_) => return invalid(),
            Err(error) => return error,
        };
        let limit = filter.limit.unwrap_or(200).min(1000);
        let offset = filter.offset.unwrap_or_default();
        let now = now_ms();
        let q = filter
            .search
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let guard = self.sessions.entries.lock().await;
        let mut rows = guard
            .values()
            .filter(|e| filter.includes(e, now, &q))
            .collect::<Vec<_>>();
        rows.sort_unstable_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.key.cmp(&b.key))
        });
        let total = rows.len();
        let page = rows
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|e| {
                let mut item = session_ops::project(
                    e,
                    filter.include_derived_titles,
                    filter.include_last_message,
                );
                if let Some(mode) = &filter.row_mode {
                    item["rowMode"] = json!(mode);
                }
                item
            })
            .collect::<Vec<_>>();
        drop(guard);
        let count = page.len();
        let next = offset.saturating_add(count);
        let mut result = json!({
            "ts":now,"path":SESSION_STORE_PATH,"count":count,"totalCount":total,
            "limitApplied":limit,"offset":offset,"hasMore":next<total,
            "nextOffset":(next<total).then_some(next),
            "defaults":{"modelProvider":null,"model":null,"contextTokens":null},
        });
        if filter.row_mode.as_deref() == Some("sidebar") {
            let hash =
                BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(json!(page).to_string().as_bytes()));
            result["rowsRevision"] = json!(hash);
            if filter.if_rows_revision.as_ref() == Some(&hash) {
                result["rowsUnchanged"] = json!(true);
                result["sessions"] = json!([]);
                return RpcDispatchOutcome::Handled(result);
            }
        }
        result["sessions"] = Value::Array(page);
        RpcDispatchOutcome::Handled(result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request};
    use super::*;

    #[tokio::test]
    async fn stable_pages_sorted_revision_and_safe_fields() {
        let rpc = RpcDispatcher::new();
        for id in ["one", "two", "three"] {
            let key = format!("agent:main:session:{id}");
            read(&rpc, "sessions.create", json!({"key":key,"displayName":id})).await;
            let mut rows = rpc.sessions.entries.lock().await;
            let entry = rows.get_mut(&key).unwrap();
            entry.updated_at_ms = 123;
            entry.last_account_id = Some("private".into());
            entry.auth_profile_override = Some("credential".into());
            entry.last_to = Some("private".into());
        }
        let mut q = json!({"rowMode":"sidebar","offset":0,"limit":2});
        let first = read(&rpc, "sessions.list", q.clone()).await;
        assert_eq!(first["count"], 2);
        assert_eq!(first["totalCount"], 3);
        assert_eq!(first["nextOffset"], 2);
        assert_eq!(first["sessions"][0]["displayName"], "one");
        assert_eq!(first["sessions"][1]["displayName"], "three");
        assert!(!first.to_string().contains("private"));
        assert!(!first.to_string().contains("credential"));
        q["ifRowsRevision"] = first["rowsRevision"].clone();
        let cached = read(&rpc, "sessions.list", q.clone()).await;
        assert_eq!(cached["rowsUnchanged"], true);
        assert_eq!(cached["sessions"], json!([]));
        assert_eq!(cached["count"], 2);
        q["offset"] = json!(2);
        let last = read(&rpc, "sessions.list", q.clone()).await;
        assert_eq!(last["hasMore"], false);
        assert_eq!(last["sessions"][0]["displayName"], "two");
        assert_ne!(last["rowsRevision"], first["rowsRevision"]);
        q["search"] = json!("TWO");
        q["offset"] = json!(0);
        assert_eq!(read(&rpc, "sessions.list", q).await["count"], 1);
        for args in [
            json!({"limit":0}),
            json!({"offset":-1}),
            json!({"ownerId":"not-supported"}),
            json!({"activeMinutes":0}),
            json!({"rowMode":"unknown"}),
        ] {
            let mut q = args;
            q["source"] = json!("sidebar");
            assert!(matches!(
                request(&rpc, "sessions.list", q).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
    }
}
