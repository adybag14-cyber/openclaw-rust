//! A replace-on-write session progress card. Local clients do not have
//! hosted sharing ACLs: restrict the card to its verified device instead.
//! Markdown is inert data, never rendered or passed to an agent here.
use super::*;
use local_chat::{check_agent, install};
use session_feedback::Principal;

const MAX_MARKDOWN: usize = 8192;
const MAX_STEPS: usize = 50;
const MAX_STEP: usize = 512;
const MAX_REVISION: u64 = (1_u64 << 53) - 1;
const INVALID: &str = "invalid progress card parameters";
const UNAVAILABLE: &str = "progress card unavailable for this session";

pub(crate) fn handles(method: &str) -> bool {
    matches!(method, "progresscard.get" | "progresscard.put")
}

#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Step {
    step: String,
    status: String,
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Content {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steps: Vec<Step>,
}

fn visible(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !matches!(*c,
                '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
                '\u{2060}'..='\u{2064}' | '\u{206a}'..='\u{206f}' |
                '\u{feff}' | '\u{e0000}'..='\u{e007f}'
            )
        })
        .collect()
}
fn blank(s: &str) -> bool {
    s.chars().all(|c| c.is_whitespace() && c != '\u{85}')
}
impl Content {
    fn normalize(markdown: Option<String>, mut steps: Vec<Step>) -> Result<Self, String> {
        if markdown.as_ref().is_some_and(|s| s.len() > MAX_MARKDOWN) {
            return Err(format!(
                "progress card markdown exceeds {MAX_MARKDOWN} UTF-8 bytes"
            ));
        }
        let markdown = markdown.as_deref().map(visible).filter(|s| !blank(s));
        if steps.len() > MAX_STEPS {
            return Err(format!("plan can contain at most {MAX_STEPS} steps"));
        }
        let mut active = 0;
        for (index, step) in steps.iter_mut().enumerate() {
            if step.step.len() > MAX_STEP {
                return Err(format!("plan[{index}].step exceeds {MAX_STEP} UTF-8 bytes"));
            }
            step.step = visible(&step.step);
            if blank(&step.step) {
                return Err(format!("plan[{index}].step must not be empty"));
            }
            match step.status.as_str() {
                "pending" | "completed" => {}
                "in_progress" => active += 1,
                _ => {
                    return Err(format!(
                        "plan[{index}].status must be one of pending, in_progress, completed"
                    ))
                }
            }
        }
        if active > 1 {
            return Err("plan can contain at most one in_progress step".into());
        }
        Ok(Self { markdown, steps })
    }
    fn is_empty(&self) -> bool {
        self.markdown.is_none() && self.steps.is_empty()
    }
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct State {
    revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Stored>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    actor: String,
    updated_at: u64,
    content: Content,
}

impl State {
    pub(super) fn is_empty(&self) -> bool {
        self.revision == 0 && self.value.is_none()
    }
    pub(super) fn reset(&mut self) {
        // A never-used session has no card row. Once created, even
        // a cleared row retains its revision. Every reset updates it
        // just like an unconditional clear.
        if !self.is_empty() {
            self.value = None;
            self.revision = self.revision.saturating_add(1);
        }
    }
    fn project(&self, key: &str, actor: &str) -> Value {
        let Some(card) = self.value.as_ref().filter(|v| v.actor == actor) else {
            return Value::Null;
        };
        let mut value = json!(card.content);
        value["sessionKey"] = json!(key);
        value["revision"] = json!(self.revision);
        value["updatedAt"] = json!(card.updated_at);
        value
    }
    fn replace(
        &mut self,
        actor: String,
        content: Content,
        expected: Option<u64>,
    ) -> Result<bool, &'static str> {
        if self.value.as_ref().is_some_and(|c| c.actor != actor) {
            return Err(UNAVAILABLE);
        }
        if let Some(expected) = expected {
            if !content.is_empty() {
                return Err("expectedRevision is only valid when clearing a card");
            }
            if expected != self.revision || self.value.is_none() {
                return Ok(false);
            }
        }
        if !self.is_empty() || !content.is_empty() {
            if self.revision >= MAX_REVISION {
                return Err(UNAVAILABLE);
            }
            self.revision += 1;
            self.value = (!content.is_empty()).then(|| Stored {
                actor,
                updated_at: now_ms(),
                content,
            });
        }
        Ok(true)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    session_key: String,
    agent_id: Option<String>,
    markdown: Option<String>,
    plan: Option<Vec<Step>>,
    expected_revision: Option<u64>,
}

impl RpcDispatcher {
    pub(crate) async fn progress_card<G>(
        &self,
        req: &RpcRequestFrame,
        caller: Option<(&presence::Peer, &Principal)>,
        authority: impl FnOnce() -> Option<G>,
    ) -> RpcDispatchOutcome {
        let Some((peer, principal)) = caller else {
            return RpcDispatchOutcome::bad_request("progress cards require a signed v4 profile");
        };
        let method = normalize(&req.method);
        let put = method == "progresscard.put";
        if !handles(&method)
            || (put && !principal.writer && !principal.admin)
            || !req
                .params
                .as_object()
                .is_some_and(|obj| obj.values().all(|v| !v.is_null()))
        {
            return RpcDispatchOutcome::bad_request(INVALID);
        }
        // Bound collection sizes before deserializing a second copy.
        if req
            .params
            .get("plan")
            .and_then(Value::as_array)
            .is_some_and(|v| v.len() > MAX_STEPS)
            || req
                .params
                .get("markdown")
                .and_then(Value::as_str)
                .is_some_and(|v| v.len() > MAX_MARKDOWN)
            || !bounded_text_mutation(&req.params)
        {
            return RpcDispatchOutcome::bad_request(INVALID);
        }
        let Ok(input) = Input::deserialize(&req.params) else {
            return RpcDispatchOutcome::bad_request(INVALID);
        };
        let key = match check_agent(&input.session_key, input.agent_id.as_deref()) {
            Ok(key) => key,
            Err(e) => return RpcDispatchOutcome::bad_request(e),
        };
        if (!put
            && (input.markdown.is_some()
                || input.plan.is_some()
                || input.expected_revision.is_some()))
            || input
                .expected_revision
                .is_some_and(|n| n == 0 || n > MAX_REVISION)
        {
            return RpcDispatchOutcome::bad_request(INVALID);
        }
        let content = match Content::normalize(input.markdown, input.plan.unwrap_or_default()) {
            Ok(v) => v,
            Err(e) => return RpcDispatchOutcome::bad_request(e),
        };
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session store unavailable");
        }
        let runtime = self.sessions.runtime.lock().await;
        let mut rows = self.sessions.entries.lock().await;
        let Some(_current) = authority() else {
            return RpcDispatchOutcome::bad_request(UNAVAILABLE);
        };
        let Some(row) = rows.get(&key) else {
            return if put {
                RpcDispatchOutcome::bad_request(UNAVAILABLE)
            } else {
                RpcDispatchOutcome::Handled(json!({"card":null}))
            };
        };
        let actor = principal.actor(&row.session_id);
        if !put {
            return RpcDispatchOutcome::Handled(json!({"card":row.card.project(&key,&actor)}));
        }
        if row.sidebar.archived() {
            return RpcDispatchOutcome::bad_request(UNAVAILABLE);
        }
        let mut row = row.clone();
        let changed = match row
            .card
            .replace(actor.clone(), content, input.expected_revision)
        {
            Ok(changed) => changed,
            Err(e) => return RpcDispatchOutcome::bad_request(e),
        };
        let card = row.card.project(&key, &actor);
        if changed && install(&runtime, &mut rows, row).is_err() {
            return RpcDispatchOutcome::internal_error("could not persist progress card");
        }
        if input.expected_revision.is_none() || card.is_null() {
            peer.card_notice(json!({"sessionKey":key,"revision":card.get("revision")}));
        }
        RpcDispatchOutcome::Handled(json!({"card":card}))
    }
}

#[cfg(test)]
mod tests;
