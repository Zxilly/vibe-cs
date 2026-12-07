use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;
use vibe_cs_agent::Cancellation;
use vibe_cs_domain::{
    AgentSessionEntry, AgentToolCall as DomainAgentToolCall, AgentToolCallStatus,
};

use crate::bridge::DesktopBridge;

#[derive(Debug, Clone)]
pub(crate) struct AgentBridge {
    pub(super) storage: vibe_cs_storage::Storage,
    pub(super) dispatcher: DesktopBridge,
    pub(super) chat_gate: Arc<Semaphore>,
    session_locks: Arc<Mutex<HashMap<Uuid, Weak<Mutex<()>>>>>,
    pub(super) cancellations: Arc<Mutex<HashMap<Uuid, Arc<Cancellation>>>>,
}

impl AgentBridge {
    pub(crate) fn new(storage: vibe_cs_storage::Storage, dispatcher: DesktopBridge) -> Self {
        Self {
            storage,
            dispatcher,
            chat_gate: Arc::new(Semaphore::new(2)),
            session_locks: Arc::new(Mutex::new(HashMap::new())),
            cancellations: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(super) async fn session_lock(&self, session_id: Uuid) -> Arc<Mutex<()>> {
        let mut locks = self.session_locks.lock().await;
        if let Some(lock) = locks.get(&session_id).and_then(Weak::upgrade) {
            return lock;
        }
        if locks.len() >= 256 {
            locks.retain(|_, lock| lock.strong_count() > 0);
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(session_id, Arc::downgrade(&lock));
        lock
    }
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "DesktopAgentStatus")]
pub(crate) struct AgentStatus {
    pub(super) runtime_available: bool,
    pub(super) configured: bool,
    pub(super) provider: String,
    pub(super) model: String,
    pub(super) streaming: bool,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export, rename = "DesktopAgentToolCallStarted")]
pub(crate) struct AgentToolCallStarted {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) input: Value,
}

#[derive(Debug, Clone, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export, rename = "DesktopAgentChatInput")]
pub(crate) struct AgentChatInput {
    pub(super) request_id: Uuid,
    pub(super) session_id: Uuid,
    pub(super) project_id: Uuid,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(super) retry_of: Option<Uuid>,
    pub(super) workspace_context: AgentWorkspaceContext,
    pub(super) message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export, rename = "DesktopAgentWorkspaceContext")]
pub(crate) struct AgentWorkspaceContext {
    pub(crate) project_id: Uuid,
    pub(crate) lens: AgentEditingLens,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) selected_clip_id: Option<Uuid>,
    pub(crate) selected_clip_ids: Vec<Uuid>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) target_track_id: Option<Uuid>,
    pub(crate) target_track_ids: Vec<Uuid>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) playhead_seconds: Option<f64>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) range_in_seconds: Option<f64>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) range_out_seconds: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename = "DesktopAgentEditingLens")]
pub(crate) enum AgentEditingLens {
    Quick,
    Multitrack,
}

fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "type"
)]
#[ts(export, rename = "DesktopAgentEvent")]
pub(crate) enum AgentEvent {
    Started { session_id: Uuid },
    TextDelta { delta: String },
    ToolCallStarted { tool_call: AgentToolCallStarted },
    ToolCallFinished { tool_call: DomainAgentToolCall },
    Complete { turn: AgentSessionEntry },
}

pub(super) fn domain_tool_call(value: vibe_cs_agent::CapturedToolCall) -> DomainAgentToolCall {
    DomainAgentToolCall {
        id: value.id,
        name: value.name,
        input: value.input,
        output: value.output,
        status: match value.status {
            vibe_cs_agent::CapturedToolCallStatus::Completed => AgentToolCallStatus::Completed,
            vibe_cs_agent::CapturedToolCallStatus::Failed => AgentToolCallStatus::Failed,
            vibe_cs_agent::CapturedToolCallStatus::AwaitingConfirmation => {
                AgentToolCallStatus::AwaitingConfirmation
            }
        },
    }
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "DesktopAgentChatResult")]
pub(crate) struct AgentChatResult {
    pub(super) session_id: Uuid,
    pub(super) turn: AgentSessionEntry,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "DesktopAgentCommandError")]
pub(crate) struct AgentCommandError {
    status: u16,
    code: String,
    pub(super) message: String,
}

impl AgentCommandError {
    pub(super) fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "invalid_agent_request".to_owned(),
            message: message.into(),
        }
    }

    pub(super) fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: 503,
            code: "agent_unavailable".to_owned(),
            message: message.into(),
        }
    }

    pub(super) fn internal(message: impl Into<String>) -> Self {
        Self {
            status: 500,
            code: "agent_failed".to_owned(),
            message: message.into(),
        }
    }
}

pub(super) fn validate_workspace_context(input: &AgentChatInput) -> Result<(), AgentCommandError> {
    if input.workspace_context.project_id != input.project_id {
        return Err(AgentCommandError::invalid(
            "agent workspace context targets another Project",
        ));
    }
    let context = &input.workspace_context;
    if [
        context.playhead_seconds,
        context.range_in_seconds,
        context.range_out_seconds,
    ]
    .into_iter()
    .flatten()
    .any(|seconds| !seconds.is_finite() || seconds < 0.0)
    {
        return Err(AgentCommandError::invalid(
            "workspace playhead and In/Out positions must be finite, non-negative seconds",
        ));
    }
    Ok(())
}
