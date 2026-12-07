use std::sync::Arc;

use tauri::ipc::Channel;
use vibe_cs_agent::Cancellation;
use vibe_cs_domain::{
    AGENT_SESSION_MAX_CONTENT_CHARS, AGENT_SESSION_MAX_TOOL_CALLS,
    AgentToolCall as DomainAgentToolCall, AgentTurnMetadata, AgentTurnStatus, AgentTurnUpdate,
};

use super::types::{AgentCommandError, AgentEvent};

const TEXT_DELTA_BATCH_BYTES: usize = 256;

pub(super) struct CancelAgentOnDrop(pub(super) Arc<Cancellation>);

impl Drop for CancelAgentOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Default)]
pub(super) struct AgentTurnProgress {
    pub(super) content: String,
    pending_text: String,
    pub(super) tool_calls: Vec<DomainAgentToolCall>,
    pub(super) omitted_tools: usize,
    pub(super) text_truncated: bool,
}

pub(super) struct AgentTurnStream {
    channel: Channel<AgentEvent>,
    pub(super) cancellation: Arc<Cancellation>,
    progress: std::sync::Mutex<AgentTurnProgress>,
    pub(super) heartbeat: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl AgentTurnStream {
    pub(super) fn new(channel: Channel<AgentEvent>, cancellation: Arc<Cancellation>) -> Self {
        Self {
            channel,
            cancellation,
            progress: std::sync::Mutex::new(AgentTurnProgress::default()),
            heartbeat: std::sync::Mutex::new(None),
        }
    }

    pub(super) fn send(&self, event: AgentEvent) {
        let event = {
            let mut progress = self.progress.lock().expect("Agent projection lock");
            match event {
                AgentEvent::TextDelta { delta } => {
                    let remaining = AGENT_SESSION_MAX_CONTENT_CHARS
                        .saturating_sub(progress.content.chars().count());
                    progress.text_truncated |= delta.chars().count() > remaining;
                    progress.content.extend(delta.chars().take(remaining));
                    progress.pending_text.push_str(&delta);
                    if progress.pending_text.len() < TEXT_DELTA_BATCH_BYTES {
                        return;
                    }
                    AgentEvent::TextDelta {
                        delta: std::mem::take(&mut progress.pending_text),
                    }
                }
                AgentEvent::ToolCallFinished { ref tool_call } => {
                    if progress.tool_calls.len() == AGENT_SESSION_MAX_TOOL_CALLS {
                        progress.tool_calls.remove(0);
                        progress.omitted_tools += 1;
                    }
                    progress.tool_calls.push(tool_call.clone());
                    event
                }
                _ => event,
            }
        };
        if self.channel.send(event).is_err() {
            self.cancellation.cancel();
        }
    }

    pub(super) fn flush(&self) {
        let delta = std::mem::take(
            &mut self
                .progress
                .lock()
                .expect("Agent projection lock")
                .pending_text,
        );
        if !delta.is_empty() && self.channel.send(AgentEvent::TextDelta { delta }).is_err() {
            self.cancellation.cancel();
        }
    }

    pub(super) fn build_terminal_update(
        &self,
        result: Result<AgentTurnMetadata, AgentCommandError>,
    ) -> AgentTurnUpdate {
        let cancelled = self.cancellation.is_cancelled();
        let progress = self.progress.lock().expect("Agent projection lock");
        let mut content = progress.content.clone();
        let mut notices = Vec::new();
        if progress.omitted_tools > 0 {
            notices.push(format!(
                "{} earlier tool results omitted",
                progress.omitted_tools
            ));
        }
        if progress.text_truncated {
            notices.push("reply text abbreviated".to_owned());
        }
        if !notices.is_empty() {
            let notice = format!("\n[Bounded turn record: {}.]", notices.join("; "));
            content = content
                .chars()
                .take(AGENT_SESSION_MAX_CONTENT_CHARS - notice.chars().count())
                .collect();
            content.push_str(&notice);
        }
        AgentTurnUpdate {
            expected_status: AgentTurnStatus::Streaming,
            status: if cancelled {
                AgentTurnStatus::Cancelled
            } else if result.is_ok() {
                AgentTurnStatus::Completed
            } else {
                AgentTurnStatus::Failed
            },
            content,
            tool_calls: progress.tool_calls.clone(),
            error: if cancelled {
                None
            } else {
                result.as_ref().err().map(|error| error.message.clone())
            },
            metadata: result.ok().map(Box::new),
        }
    }

    pub(super) fn stop_heartbeat(&self) {
        if let Some(task) = self.heartbeat.lock().expect("Agent heartbeat lock").take() {
            task.abort();
        }
    }
}

impl Drop for AgentTurnStream {
    fn drop(&mut self) {
        self.stop_heartbeat();
    }
}
