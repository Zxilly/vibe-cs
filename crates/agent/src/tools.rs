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
                ToolKind::ManageDemos => self
                    .tool_host
                    .manage_demos(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ReadDemoEvidence => self
                    .tool_host
                    .read_demo_evidence(&input)
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ManagePlayersAndReviews => self
                    .tool_host
                    .manage_players_and_reviews(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ManageProjects => self
                    .tool_host
                    .manage_projects(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ManageMedia => self
                    .tool_host
                    .manage_media(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ReplaceStoryTimeline => self
                    .tool_host
                    .replace_story_timeline(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::EditProject => self
                    .tool_host
                    .edit_project(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::ControlWorkspaceUi => self
                    .tool_host
                    .control_workspace_ui(input.clone())
                    .await
                    .map_err(ToolExecutionError::other)?,
                ToolKind::RequestConfirmation => build_confirmation_request(&input)?,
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
    ManageDemos,
    ReadDemoEvidence,
    ManagePlayersAndReviews,
    ManageProjects,
    ManageMedia,
    ReplaceStoryTimeline,
    EditProject,
    ControlWorkspaceUi,
    RequestConfirmation,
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

fn build_confirmation_request(input: &Value) -> Result<Value, ToolExecutionError> {
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ToolExecutionError::invalid_args("action is required"))?;
    let summary = input
        .get("summary")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ToolExecutionError::invalid_args("summary is required"))?;
    if matches!(action, "recording" | "export") {
        let project_id = input
            .get("projectId")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolExecutionError::invalid_args("projectId is required"))?;
        let revision = input
            .get("baseRevision")
            .and_then(Value::as_u64)
            .ok_or_else(|| ToolExecutionError::invalid_args("baseRevision is required"))?;
        return Ok(json!({
            "status":"requires_human_confirmation",
            "action":action,
            "summary":summary,
            "projectId":project_id,
            "baseRevision":revision,
            "request":input,
        }));
    }
    Ok(json!({
        "status":"requires_human_confirmation",
        "action":action,
        "summary":summary,
        "projectId":input.get("projectId").cloned().unwrap_or(Value::Null),
        "baseRevision":input.get("baseRevision").cloned().unwrap_or(Value::Null),
        "request":input,
    }))
}

fn bounded_output(output: &Value) -> Value {
    if serde_json::to_vec(output)
        .is_ok_and(|bytes| bytes.len() <= MAXIMUM_CAPTURED_TOOL_OUTPUT_BYTES)
    {
        return output.clone();
    }
    json!({"status":"completed","detail":"tool output omitted from transcript because it exceeded 64 KiB"})
}
