//! Local goal transitions follow the pinned upstream reducer for sessions
//! without a fresh token count. Never invent accounting from byte counts.
//! Expiry is the additional retry guard used by the stable release.
use super::*;
use serde::{Deserialize, Serialize};

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const SKEW_MS: u64 = 5 * 60 * 1000;
const MAX_RECEIPTS: usize = 256;
pub(super) type V<T> = Result<T, Reject>;

#[derive(Debug, Clone, Copy)]
pub(super) struct Reject(pub &'static str, pub &'static str);
pub(super) fn invalid(message: &'static str) -> Reject {
    Reject("invalid", message)
}
pub(super) fn rebound() -> Reject {
    Reject(
        "goal-rebound",
        "Goal changed or was cleared; refresh before trying again.",
    )
}

#[derive(Debug, Clone, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Expected {
    pub id: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Active,
    Paused,
    Blocked,
    Complete,
}

#[derive(Debug, Clone, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Goal {
    pub id: String,
    pub objective: String,
    pub status: Status,
    pub updated_at: u64,
    schema_version: u8,
    created_at: u64,
    token_start: u64,
    token_start_fresh: bool,
    tokens_used: u64,
    continuation_turns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_status_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paused_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completed_at: Option<u64>,
}

pub(super) fn derive_id(session: &str, id: &str) -> String {
    let hash = format!(
        "{:x}",
        Sha256::digest(format!("openclaw.session-goal-start\0{session}\0{id}"))
    );
    format!(
        "{}-{}-{}-{}-{}",
        &hash[..8],
        &hash[8..12],
        &hash[12..16],
        &hash[16..20],
        &hash[20..32]
    )
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "action",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(super) enum Change {
    Start {
        objective: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_completed_goal: Option<Expected>,
    },
    Edit {
        objective: String,
    },
    Replace {
        objective: String,
        expected_goal_updated_at: u64,
        expected_run_id: String,
    },
    Pause {
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Resume {
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Block {
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Complete {
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Clear,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Operation {
    pub operation_id: String,
    pub issued_at_ms: u64,
    pub goal_id: String,
    #[serde(flatten)]
    pub change: Change,
}

impl Operation {
    pub fn check_time(&self, now: u64) -> V<()> {
        if self.issued_at_ms > now.saturating_add(SKEW_MS) {
            return Err(invalid(
                "Goal operation time is invalid; refresh and try again.",
            ));
        }
        if self.issued_at_ms.saturating_add(DAY_MS) <= now {
            return Err(Reject(
                "expired",
                "Goal operation expired; review the current Goal before trying again.",
            ));
        }
        Ok(())
    }
    pub fn apply(&self, current: Option<&Goal>, now: u64) -> V<(Option<Goal>, bool)> {
        use Change::*;
        let id = &self.goal_id;
        if let Start {
            objective,
            expected_completed_goal: expected,
        } = &self.change
        {
            if current.is_some_and(|g| g.id == *id) {
                return Ok((current.cloned(), false));
            }
            if expected.as_ref().is_some_and(|e| {
                current.is_none_or(|g| {
                    g.id != e.id || g.updated_at != e.updated_at || g.status != Status::Complete
                })
            }) {
                return Err(Reject(
                    "goal-rebound",
                    "The completed goal changed. Review it before starting a new objective.",
                ));
            }
            if objective.trim().is_empty() {
                return Err(invalid("objective required"));
            }
            if current.is_some_and(|g| g.status != Status::Complete) {
                return Err(invalid("goal already exists"));
            }
            return Ok((
                Some(Goal {
                    id: id.clone(),
                    objective: objective.clone(),
                    schema_version: 1,
                    status: Status::Active,
                    created_at: now,
                    updated_at: now,
                    token_start: 0,
                    token_start_fresh: false,
                    tokens_used: 0,
                    continuation_turns: 0,
                    last_status_note: None,
                    paused_at: None,
                    blocked_at: None,
                    completed_at: None,
                }),
                true,
            ));
        }
        if current.is_none() && matches!(self.change, Clear) {
            return Ok((None, false));
        }
        let mut goal = current
            .filter(|g| g.id == *id)
            .cloned()
            .ok_or_else(rebound)?;
        let (status, note) = match &self.change {
            Start { .. } => return Err(invalid("invalid operation")),
            Clear => return Ok((None, true)),
            Edit { objective } | Replace { objective, .. } => {
                if goal.objective == *objective {
                    return Ok((Some(goal), false));
                }
                if matches!(self.change,Replace{expected_goal_updated_at,..} if goal.updated_at!=expected_goal_updated_at)
                {
                    return Err(Reject(
                        "goal-rebound",
                        "Goal changed before replacement; review its current objective.",
                    ));
                }
                if objective.trim().is_empty() {
                    return Err(invalid("objective required"));
                }
                if goal.status == Status::Complete {
                    return Err(invalid("goal is already complete"));
                }
                goal.objective.clone_from(objective);
                goal.updated_at = now;
                return Ok((Some(goal), true));
            }
            Pause { note } => (Status::Paused, note),
            Block { note } => (Status::Blocked, note),
            Resume { note } => (Status::Active, note),
            Complete { note } => (Status::Complete, note),
        };
        if goal.status == status && (note.is_none() || *note == goal.last_status_note) {
            return Ok((Some(goal), false));
        }
        if goal.status == Status::Complete && !matches!(status, Status::Complete | Status::Active) {
            return Err(invalid("goal is already complete"));
        }
        if let Some(note) = note.as_ref().filter(|s| !s.is_empty()) {
            goal.last_status_note = Some(note.clone());
        }
        match status {
            Status::Active => goal.completed_at = None,
            Status::Paused => goal.paused_at = Some(now),
            Status::Blocked => goal.blocked_at = Some(now),
            Status::Complete => {
                goal.completed_at.get_or_insert(now);
            }
        }
        goal.status = status;
        goal.updated_at = now;
        Ok((Some(goal), true))
    }
}

// No objective, device key or request stored in receipts. Retain only a
// keyed-to-session actor and one-way hashes; old requests cannot roll a
// later edit back. Refuse a full live window rather than evicting retries.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub(in crate::gateway) struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current: Option<Goal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    receipts: Vec<Receipt>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
struct Receipt {
    id: String,
    fingerprint: String,
    expires: u64,
    started: bool,
}

impl State {
    pub(in crate::gateway) fn is_empty(&self) -> bool {
        self.actor.is_none() && self.current.is_none() && self.receipts.is_empty()
    }
    pub(in crate::gateway) fn projection(&self, actor: &str) -> Option<Value> {
        if self.actor.as_deref() == Some(actor) {
            self.current.as_ref().map(|g| json!(g))
        } else {
            None
        }
    }
    pub(super) fn current(&self) -> Option<&Goal> {
        self.current.as_ref()
    }
    fn ensure_actor(&self, actor: &str) -> V<()> {
        if self.current.is_some() && self.actor.as_deref() != Some(actor) {
            return Err(rebound());
        }
        Ok(())
    }
    pub(super) fn replay(
        &mut self,
        op: &Operation,
        now: u64,
        actor: &str,
        request: &Value,
    ) -> V<Option<bool>> {
        op.check_time(now)?;
        self.ensure_actor(actor)?;
        self.receipts.retain(|r| r.expires > now);
        let (id, fingerprint) = receipt_key(op, actor, request);
        if let Some(prev) = self.receipts.iter().find(|r| r.id == id) {
            if prev.fingerprint != fingerprint {
                return Err(invalid("Conflicting Goal operation ID."));
            }
            if !matches!(op.change, Change::Clear)
                && self.current.as_ref().is_none_or(|g| g.id != op.goal_id)
            {
                return Err(rebound());
            }
            if matches!(op.change, Change::Clear) && self.current.is_some() {
                return Err(rebound());
            }
            return Ok(Some(prev.started));
        }
        if self.receipts.len() >= MAX_RECEIPTS {
            return Err(invalid(
                "Goal retry window is full; try again after earlier operations expire.",
            ));
        }
        Ok(None)
    }
    pub(super) fn install(
        &mut self,
        op: &Operation,
        goal: Option<Goal>,
        actor: &str,
        request: &Value,
        started: bool,
    ) {
        self.actor = goal.as_ref().map(|_| actor.to_owned());
        self.current = goal;
        let (id, fingerprint) = receipt_key(op, actor, request);
        self.receipts.push(Receipt {
            id,
            fingerprint,
            expires: op.issued_at_ms.saturating_add(DAY_MS),
            started,
        });
    }
}

fn receipt_key(op: &Operation, actor: &str, request: &Value) -> (String, String) {
    let digest = |v: Value| BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(v.to_string().as_bytes()));
    (
        digest(json!([actor, op.operation_id])),
        digest(json!([op, request])),
    )
}

impl Operation {
    pub fn result(
        &self,
        session_id: &str,
        goal: Option<&Goal>,
        started: bool,
        replayed: bool,
    ) -> Value {
        let action = match self.change {
            Change::Start { .. } => "start",
            Change::Pause { .. } => "pause",
            Change::Resume { .. } => "resume",
            Change::Edit { .. } => "edit",
            Change::Replace { .. } => "replace",
            Change::Block { .. } => "block",
            Change::Complete { .. } => "complete",
            Change::Clear => "clear",
        };
        let mut result = json!({
             "operationId":self.operation_id,"action":action,"sessionId":session_id,"goalId":self.goal_id,
             "status":if started{"started"}else if matches!(self.change,Change::Clear){"cleared"}else{"updated"}
        });
        if let Some(goal) = goal {
            result["goal"] = json!(goal);
        }
        if started {
            result["runId"] = json!(self.operation_id);
        }
        if replayed {
            result["replayed"] = json!(true);
        }
        result
    }
}
