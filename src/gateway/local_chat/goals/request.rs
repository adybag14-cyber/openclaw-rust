use super::policy::*;
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    kind: String,
    version: u8,
    issued_at_ms: u64,
    expected_completed_goal: Option<Expected>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    session_key: String,
    agent_id: Option<String>,
    session_id: Option<String>,
    operation_id: String,
    goal_id: String,
    issued_at_ms: u64,
    action: Option<String>,
    note: Option<String>,
    objective: Option<String>,
    expected_goal_updated_at: Option<u64>,
    expected_run_id: Option<String>,
}

pub(super) struct Request {
    pub key: String,
    pub session_id: Option<String>,
    pub timeout: Duration,
    pub operation: Operation,
}

fn has_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(obj) => obj.values().any(has_null),
        Value::Array(items) => items.iter().any(has_null),
        _ => false,
    }
}

fn clean(text: &str, max: usize) -> bool {
    text.encode_utf16().count() <= max
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
}
fn op_id(id: &str) -> bool {
    valid_id(id) && id.encode_utf16().count() <= 128
}

pub(super) fn parse(req: &RpcRequestFrame) -> V<Request> {
    let bad = invalid("Invalid or unsupported Goal parameters.");
    if !crate::gateway::bounded_text_mutation(&req.params) || has_null(&req.params) {
        return Err(bad);
    }
    if req.method.eq_ignore_ascii_case("chat.send") {
        let mut params = req.params.clone();
        let intent: Intent = serde_json::from_value(
            params
                .as_object_mut()
                .and_then(|o| o.remove("intent"))
                .ok_or(bad)?,
        )
        .map_err(|_| bad)?;
        let send = Input::deserialize(&params).map_err(|_| bad)?;
        if intent.kind != "session-goal-start"
            || intent.version != 1
            || send.deliver
            || !send.attachments.is_empty()
            || !op_id(&send.idempotency_key)
            || send.session_id.as_ref().is_some_and(|id| {
                send.expected_session_id
                    .as_ref()
                    .is_some_and(|expected| id != expected)
            })
            || intent
                .expected_completed_goal
                .as_ref()
                .is_some_and(|e| !valid_id(&e.id))
        {
            return Err(bad);
        }
        let key = check_agent(&send.session_key, send.agent_id.as_deref()).map_err(invalid)?;
        let session_id = send.expected_session_id.or(send.session_id);
        if session_id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(bad);
        }
        let objective = sanitize_chat_send_message_input(&send.message).map_err(|_| bad)?;
        if objective.trim().is_empty() || !clean(&objective, 12_000) {
            return Err(invalid("Invalid Goal objective."));
        }
        return Ok(Request {
            key,
            session_id,
            timeout: Duration::from_millis(
                send.timeout_ms
                    .filter(|ms| *ms > 0)
                    .unwrap_or(60_000)
                    .min(120_000),
            ),
            operation: Operation {
                operation_id: send.idempotency_key,
                goal_id: String::new(),
                issued_at_ms: intent.issued_at_ms,
                change: Change::Start {
                    objective,
                    expected_completed_goal: intent.expected_completed_goal,
                },
            },
        });
    }
    let p = Update::deserialize(&req.params).map_err(|_| bad)?;
    let key = check_agent(&p.session_key, p.agent_id.as_deref()).map_err(invalid)?;
    if !op_id(&p.operation_id)
        || !valid_id(&p.goal_id)
        || p.session_id.as_deref().is_some_and(|id| !valid_id(id))
        || p.note.as_ref().is_some_and(|s| !clean(s, 2_000))
        || p.objective
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || !clean(s, 16_000))
    {
        return Err(bad);
    }
    let action = p.action.as_deref();
    let clear = req.method.eq_ignore_ascii_case("sessions.goal.clear");
    if clear != action.is_none() {
        return Err(bad);
    }
    let note = p.note.filter(|text| !text.is_empty());
    let change = match (
        action,
        p.objective,
        p.expected_goal_updated_at,
        p.expected_run_id,
    ) {
        (None, None, None, None) if req.params.get("note").is_none() => Change::Clear,
        (Some("edit"), Some(objective), None, None) if req.params.get("note").is_none() => {
            Change::Edit { objective }
        }
        (
            Some("replace"),
            Some(objective),
            Some(expected_goal_updated_at),
            Some(expected_run_id),
        ) if p.session_id.is_some()
            && req.params.get("note").is_none()
            && valid_id(&expected_run_id) =>
        {
            Change::Replace {
                objective,
                expected_goal_updated_at,
                expected_run_id,
            }
        }
        (Some("pause"), None, None, None) => Change::Pause { note },
        (Some("block"), None, None, None) => Change::Block { note },
        (Some("complete"), None, None, None) => Change::Complete { note },
        (Some("resume"), None, None, None) => Change::Resume { note },
        _ => return Err(bad),
    };
    Ok(Request {
        key,
        session_id: p.session_id,
        timeout: Duration::from_secs(60),
        operation: Operation {
            operation_id: p.operation_id,
            goal_id: p.goal_id,
            issued_at_ms: p.issued_at_ms,
            change,
        },
    })
}
