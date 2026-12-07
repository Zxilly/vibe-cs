mod catalog;
mod evidence;
#[cfg(test)]
mod tests;

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use rig_agent::tool::DynamicTool;
use rig_core::{
    message::ToolName,
    tool::{ToolExecutionError, ToolOutput},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

use crate::AgentToolHost;

pub use evidence::query_demo_evidence;

const MAXIMUM_CAPTURED_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CapturedToolCall {
    pub id: String,
    pub name: String,
    pub input: Value,
    pub output: Value,
    pub status: CapturedToolCallStatus,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CapturedToolCallStatus {
    Completed,
    Failed,
    AwaitingConfirmation,
}

#[derive(Debug, Clone)]
pub(crate) enum ToolLifecycleEvent {
    Started {
        id: String,
        name: String,
        input: Value,
    },
    Finished(CapturedToolCall),
}

#[derive(Debug, Default)]
struct Captures {
    tool_calls: Vec<CapturedToolCall>,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolState {
    tool_host: Arc<dyn AgentToolHost>,
    captures: Arc<Mutex<Captures>>,
    request_id: Arc<str>,
    sequence: Arc<AtomicU64>,
    lifecycle: mpsc::UnboundedSender<ToolLifecycleEvent>,
}

impl ToolState {
    pub(crate) fn new(
        tool_host: Arc<dyn AgentToolHost>,
        request_id: &str,
    ) -> (Self, mpsc::UnboundedReceiver<ToolLifecycleEvent>) {
        let (lifecycle, receiver) = mpsc::unbounded_channel();
        (
            Self {
                tool_host,
                captures: Arc::new(Mutex::new(Captures::default())),
                request_id: Arc::from(request_id),
                sequence: Arc::new(AtomicU64::new(0)),
                lifecycle,
            },
            receiver,
        )
    }

    pub(crate) async fn snapshot(&self) -> Vec<CapturedToolCall> {
        self.captures.lock().await.tool_calls.clone()
    }

    async fn execute(
        &self,
        kind: ToolKind,
        name: &str,
        input: Value,
    ) -> Result<Value, ToolExecutionError> {
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("{}:tool:{sequence}", self.request_id);
        let _ = self.lifecycle.send(ToolLifecycleEvent::Started {
            id: id.clone(),
            name: name.to_owned(),
            input: input.clone(),
        });
        let result = async {
            let output = match kind {
                ToolKind::ReadWorkspace => self
                    .tool_host
                    .read_workspace(&input)
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ReadDemoEvidence => self
                    .tool_host
                    .read_demo_evidence(&input)
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ReadCinematicContext => {
                    let ids = string_array(&input, "highlightIds", 64)?;
                    self.tool_host
                        .read_cinematic_context(&ids)
                        .await
                        .map_err(ToolExecutionError::other)?
                }
                ToolKind::ReadProjectDelivery => self
                    .tool_host
                    .read_project_delivery(&input)
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ApplyProjectPatch => self
                    .tool_host
                    .apply_project_patch(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ReplaceStoryTimeline => self
                    .tool_host
                    .replace_story_timeline(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::RequestRecording => confirmation_request("recording", &input)?,
                ToolKind::RequestExport => confirmation_request("export", &input)?,
            };
            Ok::<_, ToolExecutionError>(output)
        }
        .await;
        let (output, status) = match result {
            Ok(output) => {
                let status = if output.get("status").and_then(Value::as_str)
                    == Some("requires_human_confirmation")
                {
                    CapturedToolCallStatus::AwaitingConfirmation
                } else {
                    CapturedToolCallStatus::Completed
                };
                (output, status)
            }
            Err(error) => {
                let call = CapturedToolCall {
                    id,
                    name: name.to_owned(),
                    input,
                    output: bounded_output(&json!({ "error": error.to_string() })),
                    status: CapturedToolCallStatus::Failed,
                };
                self.captures.lock().await.tool_calls.push(call.clone());
                let _ = self.lifecycle.send(ToolLifecycleEvent::Finished(call));
                return Err(error);
            }
        };
        let call = CapturedToolCall {
            id,
            name: name.to_owned(),
            input,
            output: bounded_output(&output),
            status,
        };
        self.captures.lock().await.tool_calls.push(call.clone());
        let _ = self.lifecycle.send(ToolLifecycleEvent::Finished(call));
        Ok(output)
    }
}

#[derive(Debug, Clone, Copy)]
enum ToolKind {
    ReadWorkspace,
    ReadDemoEvidence,
    ReadCinematicContext,
    ReadProjectDelivery,
    ApplyProjectPatch,
    ReplaceStoryTimeline,
    RequestRecording,
    RequestExport,
}

#[derive(Debug)]
struct ToolDefinition {
    kind: ToolKind,
    name: &'static str,
    description: &'static str,
    parameters: Value,
}

pub(crate) fn create_tools(state: &ToolState) -> Vec<DynamicTool> {
    catalog::tool_catalog()
        .into_iter()
        .map(|tool| {
            let state = state.clone();
            DynamicTool::new(
                ToolName::new(tool.name).expect("catalog tool names are nonempty"),
                tool.description,
                tool.parameters,
                move |input| {
                    let state = state.clone();
                    Box::pin(async move {
                        state
                            .execute(tool.kind, tool.name, input)
                            .await
                            .map(ToolOutput::json)
                    })
                },
            )
        })
        .collect()
}

fn confirmation_request(kind: &str, input: &Value) -> Result<Value, ToolExecutionError> {
    let project_id = input
        .get("projectId")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolExecutionError::invalid_args("projectId is required"))?;
    let revision = input
        .get("baseRevision")
        .and_then(Value::as_u64)
        .ok_or_else(|| ToolExecutionError::invalid_args("baseRevision is required"))?;
    Ok(json!({
        "status":"requires_human_confirmation",
        "action":kind,
        "projectId":project_id,
        "baseRevision":revision,
        "request":input,
    }))
}

fn string_array(
    input: &Value,
    key: &str,
    maximum: usize,
) -> Result<Vec<String>, ToolExecutionError> {
    let values = input
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| ToolExecutionError::invalid_args(format!("{key} must be an array")))?;
    if values.is_empty() || values.len() > maximum {
        return Err(ToolExecutionError::invalid_args(format!(
            "{key} must contain 1 to {maximum} values"
        )));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= 200)
                .map(ToOwned::to_owned)
                .ok_or_else(|| ToolExecutionError::invalid_args(format!("invalid {key} value")))
        })
        .collect()
}

fn bounded_output(output: &Value) -> Value {
    if serde_json::to_vec(output)
        .is_ok_and(|bytes| bytes.len() <= MAXIMUM_CAPTURED_TOOL_OUTPUT_BYTES)
    {
        return output.clone();
    }
    json!({"status":"completed","detail":"tool output omitted from transcript because it exceeded 64 KiB"})
}
