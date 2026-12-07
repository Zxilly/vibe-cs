use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_agent::HistoryMessage;
use vibe_cs_domain::{AgentSession, AgentSessionEntry, AgentToolCall, AgentTurnStatus};

use super::bounded_chars;

const MAXIMUM_MODEL_HISTORY_MESSAGES: usize = 40;
const MAXIMUM_HISTORY_CHECKPOINT_CHARS: usize = 15_000;
const MAXIMUM_ASSISTANT_PROSE_CHARS: usize = 2_000;

/// Builds the model-facing history from the durable Agent Conversation Projection.
///
/// The current user entry and its streaming Assistant placeholder are already represented by the
/// explicit request message, so they are excluded. Completed tool evidence remains host-owned
/// structured context; unverified Assistant prose is never replayed as an Assistant authority.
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
    let checkpoint = match entry {
        AgentSessionEntry::User { content, .. } if !content.trim().is_empty() => {
            return Some(HistoryMessage {
                role: "user".to_owned(),
                content: content.clone(),
            });
        }
        AgentSessionEntry::ToolDecision {
            tool_call_id,
            decision,
            content,
            ..
        } => tool_decision_checkpoint(tool_call_id, *decision, content),
        AgentSessionEntry::Assistant {
            content,
            tool_calls,
            status: None | Some(AgentTurnStatus::Completed),
            ..
        } => json!({
            "type":"prior_turn_tool_evidence",
            "instruction":"This is host-owned history. Assistant prose is conversational context only. Any action claim without matching completed or awaiting_confirmation tool evidence is false and must be corrected before continuing.",
            "assistant_prose":bounded_chars(content.trim(), MAXIMUM_ASSISTANT_PROSE_CHARS),
            "tool_calls":tool_calls.iter().map(tool_call_evidence).collect::<Vec<_>>(),
        }),
        AgentSessionEntry::Assistant {
            tool_calls,
            status: Some(AgentTurnStatus::Failed | AgentTurnStatus::Cancelled),
            error,
            ..
        } if !tool_calls.is_empty() => json!({
            "type":"prior_turn_checkpoint",
            "instruction":"Reuse these completed structured results; continue from the first unfinished step.",
            "tool_calls":tool_calls.iter().map(tool_call_evidence).collect::<Vec<_>>(),
            "error":error,
        }),
        AgentSessionEntry::User { .. } | AgentSessionEntry::Assistant { .. } => return None,
    };
    Some(HistoryMessage {
        role: "user".to_owned(),
        content: bounded_checkpoint(&checkpoint),
    })
}

fn tool_decision_checkpoint(
    tool_call_id: &str,
    decision: vibe_cs_domain::AgentToolDecisionKind,
    content: &str,
) -> Value {
    let delivery_group = tool_call_id
        .strip_prefix("delivery:")
        .and_then(|value| Uuid::parse_str(value).ok());
    if let Some(change_group_id) = delivery_group {
        return json!({
            "type":"human_delivery_review",
            "change_group_id":change_group_id,
            "decision":match decision {
                vibe_cs_domain::AgentToolDecisionKind::Approved => "accepted",
                vibe_cs_domain::AgentToolDecisionKind::Rejected => "changes_requested",
            },
            "content":content,
        });
    }
    json!({
        "type":"human_tool_decision",
        "tool_call_id":tool_call_id,
        "decision":decision,
        "content":content,
    })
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
        "request":{
            "projectId":input.and_then(|value| value.get("projectId")),
            "baseRevision":input.and_then(|value| value.get("baseRevision")),
            "summary":input.and_then(|value| value.get("summary")),
            "operationNames":operations,
            "clipCount":input.and_then(|value| value.get("clips")).and_then(Value::as_array).map(Vec::len),
            "clipIds":input.and_then(|value| value.get("clipIds")),
        },
        "result":{
            "status":output.and_then(|value| value.get("status")),
            "action":output.and_then(|value| value.get("action")),
            "error":output.and_then(|value| value.get("error")),
            "projectRevision":output
                .and_then(|value| value.get("project"))
                .and_then(|project| project.get("revision"))
                .or_else(|| output.and_then(|value| value.get("revision"))),
            "changeGroupId":output
                .and_then(|value| value.get("changeGroup"))
                .and_then(|group| group.get("id")),
        },
    })
}

fn bounded_checkpoint(checkpoint: &Value) -> String {
    let serialized = serde_json::to_string(&checkpoint)
        .unwrap_or_else(|_| "{\"type\":\"invalid_host_checkpoint\"}".to_owned());
    if serialized.chars().count() <= MAXIMUM_HISTORY_CHECKPOINT_CHARS {
        return serialized;
    }
    let excerpt = bounded_chars(&serialized, MAXIMUM_HISTORY_CHECKPOINT_CHARS - 1_000);
    serde_json::to_string(&json!({
        "type":"prior_turn_checkpoint_excerpt",
        "instruction":"The checkpoint was bounded for model history. Reuse it, then re-read only evidence needed for unfinished steps.",
        "excerpt":excerpt,
    }))
    .unwrap_or_else(|_| "{\"type\":\"prior_turn_checkpoint_excerpt\"}".to_owned())
}
