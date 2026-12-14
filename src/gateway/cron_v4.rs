//! Local scheduler projections and optimistic job scratch. Scratch has its own
//! persisted revisions and is deliberately not part of the public job record.
use super::*;
use sha2::{Digest, Sha256};

const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Scratch {
    content: Option<String>,
    revision: u64,
    updated_at_ms: u64,
}

fn scratch_view(row: Option<&Scratch>) -> Value {
    json!({
        "scratch":row.filter(|r| r.content.is_some()),
        "currentRevision":row.map_or(0, |r| r.revision),
        "maxBytes":MAX_BYTES
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadParams {
    id: Option<String>,
    job_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetParams {
    id: Option<String>,
    job_id: Option<String>,
    content: Value,
    expected_revision: Option<u64>,
}

fn unique_id(id: Option<String>, job_id: Option<String>) -> Result<String, &'static str> {
    match (id, job_id) {
        (Some(value), None) | (None, Some(value)) if !value.trim().is_empty() => Ok(value),
        _ => Err("expected exactly one of id or jobId"),
    }
}

impl RpcDispatcher {
    pub(super) async fn handle_cron_read(
        &self,
        req: &RpcRequestFrame,
        scratch: bool,
    ) -> RpcDispatchOutcome {
        let params = match decode_params::<ReadParams>(&req.params) {
            Ok(p) => p,
            Err(e) => {
                return RpcDispatchOutcome::bad_request(format!(
                    "invalid {} params: {e}",
                    req.method
                ))
            }
        };
        let id = match unique_id(params.id, params.job_id) {
            Ok(v) => v,
            Err(e) => return RpcDispatchOutcome::bad_request(e),
        };
        if let Err(error) = self.sync_cron_runtime_from_config().await {
            return RpcDispatchOutcome::bad_request(error);
        }
        let state = self.cron.state.lock().await;
        let Some(job) = state.jobs.get(&id) else {
            return RpcDispatchOutcome::not_found("cron job not found");
        };
        RpcDispatchOutcome::Handled(if scratch {
            scratch_view(state.scratch.get(&id))
        } else {
            job_read_view(job)
        })
    }

    pub(super) async fn handle_cron_write_scratch(
        &self,
        req: &RpcRequestFrame,
    ) -> RpcDispatchOutcome {
        let p = match decode_params::<SetParams>(&req.params) {
            Ok(p) => p,
            Err(e) => {
                return RpcDispatchOutcome::bad_request(format!(
                    "invalid cron.scratch.set params: {e}"
                ))
            }
        };
        let id = match unique_id(p.id, p.job_id) {
            Ok(v) => v,
            Err(e) => return RpcDispatchOutcome::bad_request(e),
        };
        let content = match p.content {
            Value::String(s) if s.len() <= MAX_BYTES => Some(s),
            Value::Null => None,
            _ => {
                return RpcDispatchOutcome::bad_request(
                    "content must be null or at most 262144 UTF-8 bytes",
                )
            }
        };
        if req
            .params
            .get("expectedRevision")
            .is_some_and(Value::is_null)
        {
            return RpcDispatchOutcome::bad_request(
                "expectedRevision must be a nonnegative integer",
            );
        }
        if let Err(error) = self.sync_cron_runtime_from_config().await {
            return RpcDispatchOutcome::bad_request(error);
        }
        // The compare, mutation and disk commit share the same critical section
        // as cron.remove/update, including when the job is removed after a run.
        let mut state = self.cron.state.lock().await;
        if !state.jobs.contains_key(&id) {
            return RpcDispatchOutcome::not_found("cron job not found");
        }
        let current = state.scratch.get(&id).map_or(0, |r| r.revision);
        if p.expected_revision
            .is_some_and(|expected| expected != current)
        {
            return RpcDispatchOutcome::Handled(json!({
                "ok":false, "reason":"revision-conflict", "currentRevision":current
            }));
        }
        if current != 0 || content.is_some() {
            let Some(revision) = current.checked_add(1) else {
                return RpcDispatchOutcome::internal_error("scratch revision exhausted");
            };
            let old = state.scratch.insert(
                id.clone(),
                Scratch {
                    content,
                    revision,
                    updated_at_ms: now_ms(),
                },
            );
            if persist_cron_store_disk_state(&state).is_err() {
                if let Some(previous) = old {
                    state.scratch.insert(id, previous);
                } else {
                    state.scratch.remove(&id);
                }
                return RpcDispatchOutcome::internal_error("cannot persist cron scratch");
            }
        }
        let mut result = scratch_view(state.scratch.get(&id));
        result["ok"] = json!(true);
        RpcDispatchOutcome::Handled(result)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct List {
    #[serde(alias = "include_disabled")]
    include_disabled: bool,
    query: String,
    limit: Option<usize>,
    offset: usize,
    enabled: Option<String>,
    agent_id: Option<String>,
    session_key: Option<String>,
    session_agent_id: Option<String>,
    schedule_kind: Option<String>,
    last_run_status: Option<String>,
    trigger: Option<String>,
    sort_by: Option<String>,
    sort_dir: Option<String>,
    compact: bool,
    include_delivery_previews: bool,
}

fn schedule_kind(job: &CronJob) -> &'static str {
    match job.schedule {
        CronSchedule::Cron { .. } => "cron",
        CronSchedule::Every { .. } => "every",
        CronSchedule::At { .. } => "at",
    }
}

fn status(job: &CronJob) -> &'static str {
    match job.state.last_status {
        Some(CronRunStatus::Error) => "error",
        Some(CronRunStatus::Ok) => "ok",
        Some(CronRunStatus::Skipped) => "skipped",
        None => "unknown",
    }
}

pub(super) fn iso(ms: u64) -> String {
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        format_utc_date(ms),
        ms / 3_600_000 % 24,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn job_read_view(job: &CronJob) -> Value {
    let mut view = json!(job);
    for (key, target) in [
        ("nextRunAtMs", "nextRunAtMs"),
        ("lastRunAtMs", "lastRunAtMs"),
        ("lastStatus", "lastRunStatus"),
        ("lastError", "lastRunError"),
    ] {
        if let Some(value) = view["state"].get(key).cloned() {
            view[target] = value;
        }
    }
    view
}

fn project(job: &CronJob, default_agent: &str, compact: bool) -> Value {
    let mut value = if compact {
        let mut fields = json!({
            "id":job.id, "name":job.name, "enabled":job.enabled, "updatedAtMs":job.updated_at_ms,
            "nextRunAt":job.state.next_run_at_ms.map(iso), "nextRunAtMs":job.state.next_run_at_ms,
            "lastRunAt":job.state.last_run_at_ms.map(iso), "lastRunAtMs":job.state.last_run_at_ms,
            "scheduleKind":schedule_kind(job),"schedule":job.schedule
        });
        if let Some(agent) = &job.agent_id {
            fields["agentId"] = json!(agent);
        }
        if let Some(duration) = job.state.last_duration_ms {
            fields["lastDurationMs"] = json!(duration);
        }
        if let Some(s) = &job.state.last_status {
            fields["lastRunStatus"] = json!(s);
        }
        if let Some(error) = &job.state.last_error {
            fields["lastRunError"] = json!(error);
        }
        fields
    } else {
        job_read_view(job)
    };
    value["effectiveAgentId"] = json!(job.agent_id.as_deref().unwrap_or(default_agent));
    value
}

impl List {
    pub(super) fn page(
        self,
        mut jobs: Vec<CronJob>,
        default_agent: &str,
    ) -> Result<Value, &'static str> {
        let enabled = self.enabled.as_deref().unwrap_or(if self.include_disabled {
            "all"
        } else {
            "enabled"
        });
        let schedule = self.schedule_kind.as_deref().unwrap_or("all");
        let last = self.last_run_status.as_deref().unwrap_or("all");
        let trigger = self.trigger.as_deref().unwrap_or("all");
        let by = self.sort_by.as_deref().unwrap_or("nextRunAtMs");
        let direction = self.sort_dir.as_deref().unwrap_or("asc");
        if self.limit.is_some_and(|n| !(1..=200).contains(&n))
            || !matches!(enabled, "all" | "enabled" | "disabled")
            || !matches!(
                schedule,
                "all" | "at" | "every" | "cron" | "on-exit" | "event" | "stream"
            )
            || !matches!(last, "all" | "ok" | "error" | "skipped" | "unknown")
            || !matches!(trigger, "all" | "unconditional" | "conditional")
            || !matches!(by, "nextRunAtMs" | "updatedAtMs" | "name")
            || !matches!(direction, "asc" | "desc")
            || [&self.session_key, &self.session_agent_id, &self.agent_id]
                .into_iter()
                .flatten()
                .any(|s| s.trim().is_empty())
        {
            return Err("invalid cron.list filter, sort order or page size");
        }
        if self.include_delivery_previews {
            return Err("delivery previews are unavailable on this scheduler");
        }
        let query: String = self.query.trim().to_lowercase().nfc().collect();
        jobs.retain(|j| {
            let agent = j.agent_id.as_deref().unwrap_or(default_agent);
            (enabled == "all" || j.enabled == (enabled == "enabled"))
                && (schedule == "all" || schedule_kind(j) == schedule)
                && (last == "all" || status(j) == last)
                && trigger != "conditional"
                && self
                    .agent_id
                    .as_deref()
                    .is_none_or(|a| agent.eq_ignore_ascii_case(a.trim()))
                && self
                    .session_agent_id
                    .as_deref()
                    .is_none_or(|a| agent.eq_ignore_ascii_case(a.trim()))
                && self
                    .session_key
                    .as_ref()
                    .is_none_or(|s| j.session_key.as_ref() == Some(s))
                && (query.is_empty()
                    || [
                        j.id.as_str(),
                        &j.name,
                        j.description.as_deref().unwrap_or(""),
                        j.agent_id.as_deref().unwrap_or(""),
                    ]
                    .join(" ")
                    .to_lowercase()
                    .nfc()
                    .collect::<String>()
                    .contains(&query))
        });
        jobs.sort_by(|a, b| {
            let order = match by {
                "name" => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                "updatedAtMs" => a.updated_at_ms.cmp(&b.updated_at_ms),
                _ => match (a.state.next_run_at_ms, b.state.next_run_at_ms) {
                    (Some(_), None) => return std::cmp::Ordering::Less,
                    (None, Some(_)) => return std::cmp::Ordering::Greater,
                    (left, right) => left.cmp(&right),
                },
            };
            let order = if direction == "desc" {
                order.reverse()
            } else {
                order
            };
            order.then_with(|| a.id.cmp(&b.id))
        });
        // Hash the whole sorted selection, not just the requested page.
        let mut digest = Sha256::new();
        for job in &jobs {
            let row = serde_json::to_vec(&json!(job)).map_err(|_| "invalid job")?;
            digest.update(format!("{:x}", Sha256::digest(row)));
        }
        let snapshot = format!(
            "sha256:{}",
            BASE64_URL_SAFE_NO_PAD.encode(digest.finalize())
        );
        let total = jobs.len();
        let offset = self.offset.min(total);
        let limit = self
            .limit
            .unwrap_or(if total == 0 { 50 } else { total.min(200) });
        let end = (offset + limit).min(total);
        let rows: Vec<_> = jobs[offset..end]
            .iter()
            .map(|j| project(j, default_agent, self.compact))
            .collect();
        Ok(json!({
            "jobs":rows,"snapshotRevision":snapshot,"total":total,"offset":offset,"limit":limit,
            "hasMore":end<total,"nextOffset":(end<total).then_some(end)
        }))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::gateway) fn frame(method: &str, params: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "local-cron-test".into(),
            method: method.into(),
            params,
        }
    }

    pub(in crate::gateway) async fn call(
        rpc: &RpcDispatcher,
        method: &str,
        params: Value,
    ) -> Value {
        match rpc.handle_request(&frame(method, params)).await {
            RpcDispatchOutcome::Handled(v) => v,
            RpcDispatchOutcome::Error { message, .. } => {
                panic!("unexpected {method} error: {message}")
            }
            _ => panic!("missing route {method}"),
        }
    }

    pub(in crate::gateway) async fn add(rpc: &RpcDispatcher, name: &str, enabled: bool) -> Value {
        call(
            rpc,
            "cron.add",
            json!({
                "name":name,"enabled":enabled,"sessionTarget":"main","wakeMode":"next-heartbeat",
                "schedule":{"kind":"every","everyMs":60_000},
                "payload":{"kind":"systemEvent","text":"private body"}
            }),
        )
        .await
    }

    #[tokio::test]
    async fn get_list_projection_and_snapshot() {
        let rpc = RpcDispatcher::new();
        let z = add(&rpc, "Zulu", true).await;
        add(&rpc, "Café", false).await;
        let a = call(
            &rpc,
            "cron.list",
            json!({"enabled":"all", "limit":1, "compact":true,"sortBy":"name"}),
        )
        .await;
        assert_eq!(a["total"], 2);
        assert_eq!(a["jobs"][0]["name"], "Café");
        assert_eq!(a["nextOffset"], 1);
        assert_eq!(a["hasMore"], true);
        assert!(a["jobs"][0].get("payload").is_none());
        let b = call(
            &rpc,
            "cron.list",
            json!({"includeDisabled":true,"limit":1,"offset":1,"sortBy":"name"}),
        )
        .await;
        assert_eq!(a["snapshotRevision"], b["snapshotRevision"]);
        assert_eq!(b["jobs"][0]["id"], z["id"]);
        assert_eq!(b["nextOffset"], Value::Null);
        let item = call(&rpc, "cron.get", json!({"jobId":z["id"]})).await;
        assert_eq!(item["nextRunAtMs"], item["state"]["nextRunAtMs"]);
        assert!(item.get("effectiveAgentId").is_none());
        let disabled=call(&rpc,"cron.list",json!({"query":"CAFE\u{301}","enabled":"disabled","scheduleKind":"every","lastRunStatus":"unknown"})).await;
        assert_eq!(disabled["total"], 1);
        assert_ne!(disabled["snapshotRevision"], a["snapshotRevision"]);
        for params in [
            json!({"sortDir":"invalid"}),
            json!({"limit":201}),
            json!({"limit":0}),
            json!({"trigger":"sometimes"}),
        ] {
            assert!(matches!(
                rpc.handle_request(&frame("cron.list", params)).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
    }

    #[tokio::test]
    async fn scratch_tombstones_are_durable_private_and_compare_and_swap() {
        let path = std::env::temp_dir().join(format!(
            "openclaw-optimistic-{}-{}.json",
            std::process::id(),
            now_ms()
        ));
        assert!(!path.exists());
        let rpc = RpcDispatcher::new();
        let store = json!({"cron":{"storePath":path}});
        super::super::tests::patch_config_cron(&rpc, store.clone()).await;
        let item = add(&rpc, "Scratch", true).await;
        let id = &item["id"];
        let name = "cron.scratch.set";
        let empty = call(&rpc, name, json!({"id":id,"content":null})).await;
        assert_eq!(
            empty,
            json!({"ok":true,"currentRevision":0,"scratch":null,"maxBytes":262144})
        );
        let request = json!({"jobId":id,"content":"scratch-only","expectedRevision":0});
        let (first, second) =
            tokio::join!(call(&rpc, name, request.clone()), call(&rpc, name, request));
        assert_ne!(first["ok"], second["ok"]);
        let conflict = if first["ok"] == false { first } else { second };
        assert_eq!(
            conflict,
            json!({"ok":false,"reason":"revision-conflict","currentRevision":1})
        );
        let read = call(&rpc, "cron.scratch.get", json!({"id":id})).await;
        assert_eq!(read["scratch"]["content"], "scratch-only");
        assert_eq!(read["scratch"]["revision"], 1);
        assert!(!call(&rpc, "cron.get", json!({"id":id}))
            .await
            .to_string()
            .contains("scratch-only"));
        for params in [
            json!({"id":id}),
            json!({"id":id,"jobId":id,"content":"ambiguous"}),
            json!({"id":id,"content":"é".repeat(MAX_BYTES/2+1)}),
            json!({"id":id,"content":null,"expectedRevision":null}),
        ] {
            assert!(matches!(
                rpc.handle_request(&frame(name, params)).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        let updated = call(
            &rpc,
            name,
            json!({"id":id,"content":null,"expectedRevision":1}),
        )
        .await;
        assert_eq!(updated["currentRevision"], 2);
        let fresh = RpcDispatcher::new();
        super::super::tests::patch_config_cron(&fresh, store).await;
        let loaded = call(&fresh, "cron.scratch.get", json!({"id":id})).await;
        assert_eq!(loaded["scratch"], Value::Null);
        assert_eq!(loaded["currentRevision"], 2);
        println!(
            "cron-fixture:{}",
            json!([empty, read, conflict, updated, loaded])
        );
        call(&fresh, "cron.remove", json!({"id":id})).await;
        let image: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(image.get("scratch").is_none());
        std::fs::remove_file(path).unwrap();
    }
}
