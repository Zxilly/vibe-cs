mod cinematic;
mod evidence;
mod runner;
mod story;
mod stream;
mod tool_host;
mod types;

#[cfg(test)]
mod tests;

use tauri::{State, ipc::Channel};
use uuid::Uuid;

pub(crate) use cinematic::seconds_to_replay_ticks;
#[allow(unused_imports)]
pub(crate) use types::{
    AgentBridge, AgentChatInput, AgentChatResult, AgentCommandError, AgentEditingLens, AgentEvent,
    AgentStatus, AgentToolCallStarted, AgentWorkspaceContext,
};

#[tauri::command]
pub(crate) async fn agent_status(
    state: State<'_, AgentBridge>,
) -> Result<AgentStatus, AgentCommandError> {
    runner::status(&state).await
}

#[tauri::command]
pub(crate) async fn agent_chat(
    state: State<'_, AgentBridge>,
    input: AgentChatInput,
    on_event: Channel<AgentEvent>,
) -> Result<AgentChatResult, AgentCommandError> {
    runner::chat(&state, input, on_event).await
}

#[tauri::command]
pub(crate) async fn agent_cancel(
    state: State<'_, AgentBridge>,
    request_id: Uuid,
) -> Result<bool, AgentCommandError> {
    runner::cancel(&state, request_id).await
}
