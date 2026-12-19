use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_agent::HistoryMessage;
use vibe_cs_domain::{AgentSession, AgentSessionEntry, AgentToolCall, AgentTurnStatus};

use super::bounded_chars;

const MAXIMUM_MODEL_HISTORY_MESSAGES: usize = 40;
const MAXIMUM_HISTORY_MESSAGE_CHARS: usize = 15_000;
const MAXIMUM_ASSISTANT_PROSE_CHARS: usize = 4_000;

/// Builds natural user/assistant multi-turn history from durable session entries.
pub(crate) fn model_history(
    session: &AgentSession,
    request_id: Uuid,
) -> Result<Vec<HistoryMessage>, String> {
    let active_turn_index = session
        .entries
        .iter()
        .position(|entry| {
            matches!(
                entry,
                AgentSessionEntry::Assistant {
                    request_id: Some(candidate),
                    status: Some(AgentTurnStatus::Pending | AgentTurnStatus::Streaming),
                    ..
                } if *candidate == request_id
            )
        })
        .ok_or_else(|| "durable Agent session does not contain the active turn".to_owned())?;
    let current_user_index = active_turn_index
        .checked_sub(1)
        .filter(|index| matches!(session.entries[*index], AgentSessionEntry::User { .. }))
        .ok_or_else(|| "active Agent turn is not preceded by its user request".to_owned())?;

    let mut history = session.entries[..current_user_index]
        .iter()
        .filter_map(history_message)
        .collect::<Vec<_>>();
    if history.len() > MAXIMUM_MODEL_HISTORY_MESSAGES {
        history.drain(..history.len() - MAXIMUM_MODEL_HISTORY_MESSAGES);
    }
    Ok(history)
}

fn history_message(entry: &AgentSessionEntry) -> Option<HistoryMessage> {
    match entry {
        AgentSessionEntry::User { content, .. } if !content.trim().is_empty() => {
            Some(HistoryMessage {
                role: "user".to_owned(),
                content: bounded_chars(content.trim(), MAXIMUM_HISTORY_MESSAGE_CHARS),
            })
        }
        AgentSessionEntry::ToolDecision {
            tool_call_id,
            decision,
            content,
            ..
        } => {
            let label = match decision {
                vibe_cs_domain::AgentToolDecisionKind::Approved => "approved",
                vibe_cs_domain::AgentToolDecisionKind::Rejected => "rejected",
            };
            Some(HistoryMessage {
                role: "user".to_owned(),
                content: bounded_chars(
                    &format!("[Human decision ({label}) on tool {tool_call_id}]: {content}"),
                    MAXIMUM_HISTORY_MESSAGE_CHARS,
                ),
            })
        }
        AgentSessionEntry::Assistant {
            content,
            tool_calls,
            status:
                None
                | Some(
                    AgentTurnStatus::Completed
                    | AgentTurnStatus::Failed
                    | AgentTurnStatus::Cancelled,
                ),
            error,
            ..
        } => {
            let prose = bounded_chars(content.trim(), MAXIMUM_ASSISTANT_PROSE_CHARS);
            if prose.is_empty() && tool_calls.is_empty() {
                return None;
            }
            let mut parts = Vec::new();
            if !prose.is_empty() {
                parts.push(prose);
            }
            if !tool_calls.is_empty() {
                let receipts = tool_calls
                    .iter()
                    .map(tool_call_evidence)
                    .collect::<Vec<_>>();
                if let Ok(serialized) = serde_json::to_string(&receipts) {
                    parts.push(format!("[Executed tools: {serialized}]"));
                }
            }
            if let Some(err) = error.as_deref().filter(|text| !text.trim().is_empty()) {
                parts.push(format!("[Turn interrupted: {}]", bounded_chars(err, 400)));
            }
            Some(HistoryMessage {
                role: "assistant".to_owned(),
                content: bounded_chars(&parts.join("\n"), MAXIMUM_HISTORY_MESSAGE_CHARS),
            })
        }
        AgentSessionEntry::User { .. } | AgentSessionEntry::Assistant { .. } => None,
    }
}

fn tool_call_evidence(call: &AgentToolCall) -> Value {
    let input = call.input.as_object();
    let output = call.output.as_object();
    let operations = input
        .and_then(|input| input.get("operations"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|operation| operation.get("op").and_then(Value::as_str))
        .collect::<Vec<_>>();
    json!({
        "id":call.id,
        "name":call.name,
        "status":call.status,
        "action":input.and_then(|value| value.get("action")).or_else(|| output.and_then(|value| value.get("action"))),
        "projectId":input.and_then(|value| value.get("projectId")),
        "summary":input.and_then(|value| value.get("summary")),
        "operationNames":operations,
        "projectRevision":output
            .and_then(|value| value.get("project"))
            .and_then(|project| project.get("revision"))
            .or_else(|| output.and_then(|value| value.get("revision"))),
        "changeGroupId":output
            .and_then(|value| value.get("changeGroup"))
            .and_then(|group| group.get("id")),
        "error":output.and_then(|value| value.get("error")),
    })
}
