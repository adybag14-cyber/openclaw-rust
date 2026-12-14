//! Bounded job-run metadata. A local dispatch record is not a model
//! transcript or proof of external delivery. Persist timing and IDs, never
//! archive a second copy of task text, webhook targets or session bodies.
use super::*;

const STORED: usize = 4096;
const STATUS: &[&str] = &["ok", "error", "skipped"];
const DELIVERY: &[&str] = &["not-requested", "unknown", "delivered", "not-delivered"];

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Receipt {
    job_id: String,
    run_id: String,
    ts: u64,
    duration_ms: Option<u64>,
    status: CronRunStatus,
    delivery_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_binding: Option<String>,
}

pub(super) fn append(state: &mut CronState, entry: CronRunLogEntry) {
    let logs = state.run_logs.entry(entry.job_id.clone()).or_default();
    if logs.len() >= MAX_CRON_RUN_LOGS_PER_JOB {
        logs.pop_front();
    }
    logs.push_back(entry);
    // Old/deleted jobs cannot make the in-memory log grow without bound.
    if state.run_logs.values().map(VecDeque::len).sum::<usize>() > STORED {
        let oldest = state
            .run_logs
            .iter()
            .filter_map(|(job, logs)| logs.front().map(|e| ((e.ts, &e.run_id), job)))
            .min_by_key(|(key, _)| *key)
            .map(|(_, id)| id.clone());
        if let Some(id) = oldest {
            if let Some(log) = state.run_logs.get_mut(&id) {
                log.pop_front();
                if log.is_empty() {
                    state.run_logs.remove(&id);
                }
            }
        }
    }
}

pub(super) fn retain(state: &CronState) -> Vec<Receipt> {
    let mut entries = state
        .run_logs
        .iter()
        .filter(|(id, _)| state.jobs.contains_key(*id))
        .flat_map(|(_, logs)| logs.iter())
        .collect::<Vec<_>>();
    entries.sort_unstable_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.run_id.cmp(&b.run_id)));
    entries
        .into_iter()
        .rev()
        .take(STORED)
        .rev()
        .filter_map(|e| {
            Some(Receipt {
                job_id: e.job_id.clone(),
                run_id: e.run_id.clone(),
                ts: e.ts,
                duration_ms: e.duration_ms,
                status: e.status.clone()?,
                delivery_status: e.delivery_status.clone(),
                history_binding: e.history_binding.clone(),
            })
        })
        .collect()
}

pub(super) fn restore(
    state: &mut CronState,
    receipts: Vec<Receipt>,
) -> Result<(), CronRegistryError> {
    let bad = || CronRegistryError::Invalid("invalid run metadata in cron store".to_owned());
    if receipts.len() > STORED {
        return Err(bad());
    }
    let mut seen = HashSet::new();
    state.run_logs.clear();
    for r in receipts {
        if !state.jobs.contains_key(&r.job_id)
            || !BASE64_URL_SAFE_NO_PAD
                .decode(&r.run_id)
                .is_ok_and(|bytes| bytes.len() == 16)
            || r.history_binding.as_ref().is_some_and(|v| {
                v.len() != 43
                    || !BASE64_URL_SAFE_NO_PAD
                        .decode(v)
                        .is_ok_and(|bytes| bytes.len() == 32)
            })
            || !seen.insert(r.run_id.clone())
            || !DELIVERY.contains(&r.delivery_status.as_str())
        {
            return Err(bad());
        }
        let logs = state.run_logs.entry(r.job_id.clone()).or_default();
        if logs.len() >= MAX_CRON_RUN_LOGS_PER_JOB {
            return Err(bad());
        }
        logs.push_back(CronRunLogEntry {
            history_binding: r.history_binding,
            ts: r.ts,
            job_id: r.job_id,
            run_id: r.run_id,
            action: "finished".into(),
            status: Some(r.status),
            delivery_status: r.delivery_status,
            error: None,
            summary: None,
            session_id: None,
            session_key: None,
            run_at_ms: Some(r.ts),
            duration_ms: r.duration_ms,
            next_run_at_ms: None,
        });
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Page {
    agent_id: Option<String>,
    scope: Option<String>,
    id: Option<String>,
    job_id: Option<String>,
    run_id: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    sort_dir: Option<String>,
    status: Option<String>,
    statuses: Option<Vec<String>>,
    delivery_status: Option<String>,
    delivery_statuses: Option<Vec<String>>,
    view: Option<String>,
    query: Option<String>,
}

fn filter_ok(one: Option<&str>, multiple: Option<&[String]>, valid: &[&str]) -> bool {
    one.is_none_or(|s| valid.contains(&s))
        && multiple.is_none_or(|list| {
            (1..=valid.len()).contains(&list.len())
                && list.iter().all(|s| valid.contains(&s.as_str()))
        })
}

fn matches(one: Option<&str>, multiple: Option<&[String]>, actual: &str) -> bool {
    if let Some(list) = multiple {
        return list.iter().any(|s| s == actual);
    }
    one.is_none_or(|s| s == actual)
}

fn status(entry: &CronRunLogEntry) -> &'static str {
    match entry.status.as_ref() {
        Some(CronRunStatus::Ok) => "ok",
        Some(CronRunStatus::Error) => "error",
        Some(CronRunStatus::Skipped) => "skipped",
        None => "",
    }
}

impl Page {
    fn allowed(
        &self,
        entry: &CronRunLogEntry,
        job: Option<&CronJob>,
        query: &str,
        default_agent: &str,
    ) -> bool {
        let agent = job.map(|j| j.agent_id.as_deref().unwrap_or(default_agent));
        if self
            .agent_id
            .as_ref()
            .is_some_and(|a| !agent.is_some_and(|s| s.eq_ignore_ascii_case(a)))
            || self.run_id.as_ref().is_some_and(|id| id != &entry.run_id)
            || !matches(
                self.status.as_deref().filter(|s| *s != "all"),
                self.statuses.as_deref(),
                status(entry),
            )
            || !matches(
                self.delivery_status.as_deref(),
                self.delivery_statuses.as_deref(),
                &entry.delivery_status,
            )
        {
            return false;
        }
        query.is_empty()
            || [
                Some(entry.job_id.as_str()),
                Some(entry.run_id.as_str()),
                job.map(|j| j.name.as_str()),
                entry.summary.as_deref(),
                entry.error.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|s| s.to_lowercase().contains(query))
    }

    fn page(&self, state: &CronState, default_agent: &str) -> Result<Value, RpcDispatchOutcome> {
        let id = self.id.as_ref().or(self.job_id.as_ref());
        let limit = self.limit.unwrap_or(50);
        if self.id.is_some() && self.job_id.is_some()
            || !matches!(self.scope.as_deref(), None | Some("job" | "all"))
            || self.scope.as_deref() == Some("job") && id.is_none()
            || self.scope.as_deref() == Some("all") && id.is_some()
            || !matches!(self.view.as_deref(), None | Some("full" | "summary"))
            || !matches!(self.sort_dir.as_deref(), None | Some("desc" | "asc"))
            || !(1..=200).contains(&limit)
            || id.is_some_and(|value| {
                value.is_empty()
                    || value.len() > 512
                    || value.chars().any(|ch: char| {
                        ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '\\')
                    })
            })
            || self
                .agent_id
                .as_ref()
                .is_some_and(|v| !is_valid_agent_id(v))
            || self
                .run_id
                .as_ref()
                .is_some_and(|v| v.trim().is_empty() || v.len() > 256)
            || self.query.as_ref().is_some_and(|v| v.len() > 4096)
            || !filter_ok(
                self.status.as_deref().filter(|s| *s != "all"),
                self.statuses.as_deref(),
                STATUS,
            )
            || !filter_ok(
                self.delivery_status.as_deref(),
                self.delivery_statuses.as_deref(),
                DELIVERY,
            )
        {
            return Err(RpcDispatchOutcome::bad_request(
                "invalid cron.runs filter, job ID or page",
            ));
        }
        if id.is_some_and(|id| !state.jobs.contains_key(id) && !state.run_logs.contains_key(id)) {
            return Err(RpcDispatchOutcome::not_found("cron job not found"));
        }
        let query = self
            .query
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let mut rows = Vec::new();
        for (job_id, logs) in &state.run_logs {
            if id.is_some_and(|target| target != job_id) {
                continue;
            }
            let job = state.jobs.get(job_id);
            for e in logs {
                if self.allowed(e, job, &query, default_agent) {
                    rows.push(e);
                }
            }
        }
        let asc = self.sort_dir.as_deref() == Some("asc");
        rows.sort_unstable_by(|a, b| {
            let order = a.ts.cmp(&b.ts).then_with(|| a.run_id.cmp(&b.run_id));
            if asc {
                order
            } else {
                order.reverse()
            }
        });
        let total = rows.len();
        let offset = self.offset.unwrap_or(0).min(total);
        let entries = rows
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|entry| {
                let mut row = json!(entry);
                if let Some(job) = state.jobs.get(&entry.job_id) {
                    row["jobName"] = json!(job.name);
                }
                row
            })
            .collect::<Vec<_>>();
        let next = offset + entries.len();
        Ok(
            json!({"entries":entries,"offset":offset,"total":total,"limit":limit,"hasMore":next<total,
            "nextOffset":(next<total).then_some(next)}),
        )
    }
}

impl RpcDispatcher {
    pub(crate) async fn runs_v4(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let page = match session_ops::parse::<Page>(req) {
            Ok(p) => p,
            Err(err) => return err,
        };
        if self.sync_cron_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("cron store unavailable");
        }
        let default_agent = self.agents.list().await.default_id;
        let guard = self.cron.state.lock().await;
        match page.page(&guard, &default_agent) {
            Ok(value) => RpcDispatchOutcome::Handled(value),
            Err(err) => err,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::cron_v4::tests::{add, call, frame};
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn page_filter_query_and_select_a_single_execution() {
        let rpc = RpcDispatcher::new();
        let task = add(&rpc, "First job", true).await;
        let other = add(&rpc, "Second job", false).await;
        let first = call(&rpc, "cron.run", json!({"id":task["id"],"mode":"force"})).await;
        let skipped = call(
            &rpc,
            "cron.run",
            json!({"jobId":other["id"],"mode":"force"}),
        )
        .await;
        assert_eq!(first["status"], "ok");
        assert_eq!(skipped["status"], "skipped");
        assert_ne!(first["runId"], skipped["runId"]);
        let page = call(
            &rpc,
            "cron.runs",
            json!({"scope":"all","limit":1,"sortDir":"asc"}),
        )
        .await;
        assert_eq!(page["total"], 2);
        assert_eq!(page["nextOffset"], 1);
        assert_eq!(page["hasMore"], true);
        let last = call(
            &rpc,
            "cron.runs",
            json!({"scope":"all","offset":1,"sortDir":"asc"}),
        )
        .await;
        assert_eq!(last["nextOffset"], Value::Null);
        assert_ne!(last["entries"][0]["runId"], page["entries"][0]["runId"]);
        let one = call(
            &rpc,
            "cron.runs",
            json!({"id":task["id"],"query":"FirSt","runId":first["runId"],
            "status":"all","deliveryStatuses":["not-requested","unknown"],"view":"summary"}),
        )
        .await;
        assert_eq!(one["total"], 1);
        assert_eq!(one["entries"][0]["jobName"], "First job");
        assert_eq!(one["entries"][0]["runId"], first["runId"]);
        let disabled = call(
            &rpc,
            "cron.runs",
            json!({"scope":"all","statuses":["skipped"],"deliveryStatus":"not-requested"}),
        )
        .await;
        assert_eq!(disabled["total"], 1);
        assert_eq!(disabled["entries"][0]["runId"], skipped["runId"]);
        println!(
            "runs-fixture:{}",
            json!([first, skipped, one["entries"][0], disabled["entries"][0]])
        );
        for params in [
            json!({"status":"error"}),
            json!({"query":"not a match"}),
            json!({"agentId":"other"}),
            json!({"deliveryStatus":"delivered"}),
            json!({"runId":"unknown"}),
        ] {
            assert_eq!(call(&rpc, "cron.runs", params).await["total"], 0);
        }
        for bad in [
            json!({"scope":"job"}),
            json!({"scope":"all","id":task["id"]}),
            json!({"scope":"unknown"}),
            json!({"id":task["id"],"jobId":other["id"]}),
            json!({"statuses":[]}),
            json!({"offset":-1}),
            json!({"limit":201}),
            json!({"view":"debug"}),
            json!({"query":null}),
            json!({"deliveryStatuses":["whatever"]}),
            json!({"sortDir":"ASC"}),
            json!({"runId":""}),
            json!({"unrecognized":1}),
        ] {
            assert!(matches!(
                rpc.runs_v4(&frame("cron.runs", bad)).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
    }

    #[tokio::test]
    async fn persisted_metadata_is_bounded_redacted_and_checked_on_reload() {
        let root =
            std::env::temp_dir().join(format!("cron-runs-{}-{}", std::process::id(), now_ms()));
        fs::create_dir(&root).unwrap();
        let path = root.join("tasks.json");
        let rpc = RpcDispatcher::new();
        let store = json!({"cron":{"storePath":path}});
        super::super::tests::patch_config_cron(&rpc, store.clone()).await;
        let task = add(&rpc, "Receipt", true).await;
        let id = &task["id"];
        let result = call(&rpc, "cron.run", json!({"id":id,"mode":"force"})).await;
        assert_eq!(result["summary"], "private body");
        let saved = fs::read(&path).unwrap();
        let mut disk: Value = serde_json::from_slice(&saved).unwrap();
        let receipt = disk["runReceipts"][0].clone();
        assert_eq!(receipt["runId"], result["runId"]);
        assert!(!receipt.to_string().contains("private body"));
        let second = RpcDispatcher::new();
        super::super::tests::patch_config_cron(&second, store).await;
        let page = call(
            &second,
            "cron.runs",
            json!({"jobId":id,"runId":result["runId"]}),
        )
        .await;
        assert_eq!(page["total"], 1);
        assert_eq!(page["entries"][0]["runId"], result["runId"]);
        assert!(!page.to_string().contains("private body"));
        let invalid = root.join("invalid.json");
        disk["runReceipts"] = json!([receipt, receipt]);
        fs::write(&invalid, disk.to_string()).unwrap();
        let load = CronRuntimeConfig {
            store_path: Some(invalid.to_string_lossy().into_owned()),
            enabled: None,
        };
        assert!(second
            .cron
            .apply_runtime_config(load.clone())
            .await
            .is_err());
        assert_eq!(
            second.cron.runs(id.as_str().unwrap(), 1).await.unwrap()[0].run_id,
            result["runId"]
        );
        disk["runReceipts"] = json!([]);
        disk["version"] = 2.into();
        fs::write(&invalid, disk.to_string()).unwrap();
        assert!(second.cron.apply_runtime_config(load).await.is_err());
        // Replacing a directory as a file must fail without committing the staged state.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(second
            .cron
            .run(id.as_str().unwrap(), CronRunMode::Force, None)
            .await
            .is_err());
        assert!(second.cron.remove(id.as_str().unwrap()).await.is_err());
        assert_eq!(
            second
                .cron
                .runs(id.as_str().unwrap(), 10)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(second.cron.list(true).await.len(), 1);
        fs::remove_dir(&path).unwrap();
        fs::remove_file(&invalid).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn runtime_retention_covers_deleted_jobs_as_well_as_per_job_limits() {
        let rpc = RpcDispatcher::new();
        let task = add(&rpc, "Test", false).await;
        let first = rpc
            .cron
            .run(task["id"].as_str().unwrap(), CronRunMode::Force, None)
            .await
            .unwrap();
        let mut state = rpc.cron.state.lock().await;
        let mut e = first.entry;
        for i in 0..MAX_CRON_RUN_LOGS_PER_JOB {
            e.ts = i as u64;
            e.run_id = BASE64_URL_SAFE_NO_PAD.encode((i as u128).to_le_bytes());
            append(&mut state, e.clone());
        }
        assert_eq!(retain(&state).len(), MAX_CRON_RUN_LOGS_PER_JOB);
        for i in 0..STORED {
            e.ts += 1;
            e.job_id = format!("old-job-{}", i / 100);
            e.run_id = BASE64_URL_SAFE_NO_PAD.encode((i as u128 + 1000).to_le_bytes());
            append(&mut state, e.clone());
        }
        assert_eq!(
            state.run_logs.values().map(VecDeque::len).sum::<usize>(),
            STORED
        );
        assert!(retain(&state).is_empty());
    }
}
