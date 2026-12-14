//! Explicit, device-owned goals for the standalone v4 loopback chat.
//! One ledger/runtime/row transaction admits a goal start or manual resume;
//! no separate command parser, implicit continuation, tools or delivery.
use super::*;
use crate::gateway::session_feedback::Principal;
pub(in crate::gateway) use policy::State;
use policy::{derive_id, invalid, rebound, Change, Reject, V};

mod policy;
mod request;

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, "sessions.goal.update" | "sessions.goal.clear")
}

impl LocalChat {
    pub(crate) async fn dispatch_goal<G>(
        self: &Arc<Self>,
        req: &RpcRequestFrame,
        connection: &str,
        principal: Option<&Principal>,
        out: &mpsc::Sender<Message>,
        authority: impl FnOnce() -> Option<G>,
    ) -> bool {
        // Reserve the start acknowledgement *before* mutating the store.
        // A full/disconnected writer cannot leave a half-admitted run.
        let Ok(Ok(slot)) = tokio::time::timeout(Duration::from_secs(3), out.reserve()).await else {
            return false;
        };
        let guard = || if out.is_closed() { None } else { authority() };
        let (frame, job) = match self.apply_goal(req, connection, principal, guard).await {
            Ok((payload, job)) => (Wire::V4.success(&req.id, payload), job),
            Err(Reject(reason, message)) => {
                let details = json!({"code":"GOAL_OPERATION_REJECTED","reason":reason});
                (Wire::V4.error(&req.id, 400, message, Some(details)), None)
            }
        };
        slot.send(Message::Text(frame.to_string()));
        if let Some(job) = job {
            self.launch_admitted(job, out, !out.is_closed());
        }
        !out.is_closed()
    }

    async fn apply_goal<G>(
        &self,
        req: &RpcRequestFrame,
        connection: &str,
        principal: Option<&Principal>,
        authority: impl FnOnce() -> Option<G>,
    ) -> V<(Value, Option<Job>)> {
        let principal = principal
            .filter(|p| p.admin || p.writer)
            .ok_or_else(|| invalid("Signed operator.write required."))?;
        let request::Request {
            key,
            session_id,
            timeout,
            operation: mut op,
        } = request::parse(req)?;
        self.rpc
            .sync_session_runtime_from_config()
            .await
            .map_err(|_| invalid("session store unavailable"))?;
        let mut ledger = self.ledger.lock().await;
        if ledger.closed {
            return Err(invalid("local chat is shutting down"));
        }
        let registry = &self.rpc.sessions;
        let runtime = registry.runtime.lock().await;
        let mut entries = registry.entries.lock().await;
        // Recheck authority after every asynchronous admission barrier,
        // then keep the live settings guard through the synchronous commit.
        // The caller uses try_lock: never wait while the store is locked.
        let _authority = authority()
            .ok_or_else(|| invalid("Session authority changed; reconnect before retrying."))?;
        let row = entries.get(&key);
        let starting = matches!(op.change, Change::Start { .. });
        let wrong_session = Reject(
            "session-rebound",
            "Session changed; refresh before changing its Goal.",
        );
        if session_id
            .as_ref()
            .is_some_and(|id| row.is_none_or(|r| r.session_id != *id))
            || (!starting && row.is_none())
        {
            return Err(wrong_session);
        }
        let mut row = row.cloned().unwrap_or_else(|| SessionEntry::new(&key));
        if row.sidebar.archived() {
            return Err(invalid(
                "Restore the archived session before changing its Goal.",
            ));
        }
        let actor = principal.actor(&row.session_id);
        if starting {
            op.goal_id = derive_id(&row.session_id, &op.operation_id);
        }
        let now = now_ms();
        if let Some(started) = row.goals.replay(&op, now, &actor, &req.params)? {
            if starting {
                let status = ledger
                    .runs
                    .get(&op.operation_id)
                    .filter(|prior| prior.key == key && prior.session_id == row.session_id)
                    .map(|prior| prior.status.ack())
                    .ok_or_else(|| {
                        invalid("Run already recorded; review history before retrying.")
                    })?;
                return Ok((json!({"runId":op.operation_id,"status":status}), None));
            }
            return Ok((
                op.result(&row.session_id, row.goals.current(), started, true),
                None,
            ));
        }
        // Once a receipt expires a caller must not turn the existing
        // goal's start ID into a fresh text prompt under the old goal.
        if starting && row.goals.current().is_some_and(|g| g.id == op.goal_id) {
            return Err(invalid(
                "Goal already started; review it before trying again.",
            ));
        }
        if starting && session_id.is_none() && entries.contains_key(&key) {
            return Err(invalid("Bind this start to the existing sessionId."));
        }
        let busy = ledger
            .runs
            .values()
            .any(|r| r.key == key && r.status.active());
        if let Change::Replace {
            expected_run_id, ..
        } = &op.change
        {
            let latest = row
                .history
                .iter()
                .rev()
                .find(|item| item.source.as_deref() == Some(USER_SOURCE));
            if busy || latest.and_then(|item| item.request_id.as_ref()) != Some(expected_run_id) {
                return Err(rebound());
            }
        }
        let (next, changed) = op.apply(row.goals.current(), now)?;
        let prompt = match &op.change {
            Change::Start { objective, .. } => Some(objective.clone()),
            Change::Resume { note } if !busy => {
                let goal = next.as_ref().ok_or_else(rebound)?;
                let mut text = format!(
                    "Continue pursuing the current goal.\nObjective: {}",
                    goal.objective
                );
                if let Some(note) = note {
                    text.push_str("\nOperator note: ");
                    text.push_str(note);
                }
                if text.encode_utf16().count() > 12_000 {
                    return Err(invalid("Goal and note exceed the local text turn limit."));
                }
                Some(text)
            }
            _ => None,
        };
        let payload = if starting {
            json!({"runId":op.operation_id,"status":"started"})
        } else {
            op.result(&row.session_id, next.as_ref(), prompt.is_some(), false)
        };
        row.goals
            .install(&op, next, &actor, &req.params, prompt.is_some());
        if changed {
            row.updated_at_ms = now;
        }
        let job = if let Some(message) = prompt {
            let turn = Turn {
                message,
                owner: connection,
                run_id: op.operation_id,
                timeout,
                fingerprint: Sha256::digest(req.params.to_string().as_bytes()).into(),
            };
            Some(
                self.commit_turn(&runtime, &mut entries, &mut ledger, row, turn)
                    .map_err(invalid)?,
            )
        } else {
            install(&runtime, &mut entries, row).map_err(invalid)?;
            None
        };
        if changed {
            registry.events.changed("goal", Some(&key));
        }
        Ok((payload, job))
    }
}

#[cfg(test)]
mod tests;
