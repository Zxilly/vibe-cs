use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use rig_core::completion::Usage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;

use crate::CapturedToolCall;

#[derive(Debug, Clone, Default)]
pub struct Cancellation {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl Cancellation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        let notified = self.notify.notified();
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub api_key: String,
    pub provider_protocol: AgentProviderProtocol,
    pub custom_instructions: String,
    pub provider_parameters: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentProviderProtocol {
    OpenAi,
    Anthropic,
}

#[derive(Debug, Clone, Default)]
pub struct AgentContext {
    pub workspace: Value,
    /// Bounded Project summary assembled by the host; never a raw Editing Document.
    pub project: Value,
}

#[async_trait]
pub trait AgentToolHost: std::fmt::Debug + Send + Sync {
    /// Read the live workspace and canonical Project Head for the current turn.
    async fn read_workspace(&self, input: &Value) -> Result<Value, String>;

    /// Query target-specific evidence from the host's authoritative Demo analyses.
    async fn read_demo_evidence(&self, input: &Value) -> Result<Value, String>;

    /// Return bounded replay-derived scenes for the requested highlight identifiers.
    async fn read_cinematic_context(&self, highlight_ids: &[String]) -> Result<Value, String>;

    /// Read the authoritative delivery gate and latest exported artifact for one Project.
    async fn read_project_delivery(&self, input: &Value) -> Result<Value, String>;

    /// Apply a bounded local edit to the canonical Project.
    async fn apply_project_patch(&self, input: Value) -> Result<Value, String>;

    /// Atomically replace the story track through one Agent-only high-level operation.
    async fn replace_story_timeline(&self, input: Value) -> Result<Value, String>;
}

#[derive(Debug, Clone)]
pub struct AgentRequest {
    pub request_id: String,
    pub message: String,
    pub history: Vec<HistoryMessage>,
    pub config: AgentConfig,
    pub context: AgentContext,
    pub tool_host: Arc<dyn AgentToolHost>,
}

#[derive(Debug, Clone)]
pub enum AgentStreamEvent {
    TextDelta(String),
    ToolCallStarted {
        id: String,
        name: String,
        input: Value,
    },
    ToolCallFinished(CapturedToolCall),
}

#[derive(Debug, Clone)]
pub struct AgentResponse {
    pub content: String,
    pub tool_calls: Vec<CapturedToolCall>,
    pub usage: Option<AgentUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cached_input_tokens: u64,
    pub reasoning_tokens: u64,
}

impl AgentUsage {
    pub(crate) fn from_reported(usage: Usage) -> Option<Self> {
        usage
            .total_tokens
            .filter(|tokens| *tokens > 0)
            .map(|total_tokens| Self {
                input_tokens: usage.input_tokens.unwrap_or(0),
                output_tokens: usage.output_tokens.unwrap_or(0),
                total_tokens,
                cached_input_tokens: usage.cached_input_tokens.unwrap_or(0),
                reasoning_tokens: usage.reasoning_tokens.unwrap_or(0),
            })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("invalid agent request: {0}")]
    Invalid(String),
    #[error("agent request was cancelled")]
    Cancelled,
    #[error("model provider request failed: {0}")]
    Provider(String),
    #[error("agent made no progress for {timeout_seconds} seconds")]
    Stalled { timeout_seconds: u64 },
}
