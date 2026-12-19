use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use uuid::Uuid;

use crate::DomainError;

pub const AGENT_SESSION_MAX_TITLE_CHARS: usize = 200;
pub const AGENT_SESSION_MAX_CONTENT_CHARS: usize = 32_000;
const AGENT_SESSION_MAX_QUERY_CHARS: usize = 200;
pub const AGENT_SESSION_MAX_TOOL_CALLS: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AgentToolCall {
    pub id: String,
    pub name: String,
    pub input: Value,
    pub output: Value,
    pub status: AgentToolCallStatus,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentToolCallStatus {
    Completed,
    Failed,
    AwaitingConfirmation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentToolDecisionKind {
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentTurnStatus {
    Pending,
    Streaming,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AgentTurnMetadata {
    pub provider: String,
    pub model: String,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub estimated_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum AgentSessionEntry {
    User {
        id: Uuid,
        at: DateTime<Utc>,
        content: String,
    },
    ToolDecision {
        id: Uuid,
        at: DateTime<Utc>,
        tool_call_id: String,
        decision: AgentToolDecisionKind,
        content: String,
    },
    Assistant {
        id: Uuid,
        at: DateTime<Utc>,
        content: String,
        tool_calls: Vec<AgentToolCall>,
        status: Option<AgentTurnStatus>,
        request_id: Option<Uuid>,
        retry_of: Option<Uuid>,
        error: Option<String>,
        metadata: Option<Box<AgentTurnMetadata>>,
    },
}

impl AgentSessionEntry {
    #[must_use]
    pub const fn id(&self) -> Uuid {
        match self {
            Self::User { id, .. } | Self::ToolDecision { id, .. } | Self::Assistant { id, .. } => {
                *id
            }
        }
    }

    #[must_use]
    pub const fn at(&self) -> DateTime<Utc> {
        match self {
            Self::User { at, .. } | Self::ToolDecision { at, .. } | Self::Assistant { at, .. } => {
                *at
            }
        }
    }

    #[must_use]
    pub fn search_text(&self) -> String {
        match self {
            Self::User { content, .. }
            | Self::ToolDecision { content, .. }
            | Self::Assistant { content, .. } => content.to_lowercase(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum AgentSessionEntryDraft {
    ToolDecision {
        tool_call_id: String,
        decision: AgentToolDecisionKind,
        content: String,
    },
}

impl AgentSessionEntryDraft {
    /// Normalizes a human decision before persistence.
    ///
    /// # Errors
    /// Returns [`DomainError::InvalidInput`] for an invalid identity or decision content.
    pub fn normalize(mut self) -> Result<Self, DomainError> {
        let Self::ToolDecision {
            tool_call_id,
            content,
            ..
        } = &mut self;
        *tool_call_id = tool_call_id.trim().to_owned();
        *content = content.trim().to_owned();
        if tool_call_id.is_empty() || tool_call_id.len() > 256 {
            return Err(invalid("agent tool decision call identity is invalid"));
        }
        if content.is_empty() || content.chars().count() > 2_000 {
            return Err(invalid("agent tool decision content is invalid"));
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentTurnUpdate {
    pub expected_status: AgentTurnStatus,
    pub status: AgentTurnStatus,
    pub content: String,
    pub tool_calls: Vec<AgentToolCall>,
    pub error: Option<String>,
    pub metadata: Option<Box<AgentTurnMetadata>>,
}

impl AgentTurnUpdate {
    /// Normalizes one conditional Assistant-turn update.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when content or tool calls exceed the current bounds.
    pub fn normalize(mut self) -> Result<Self, DomainError> {
        self.content = self.content.trim().to_owned();
        if self.content.chars().count() > AGENT_SESSION_MAX_CONTENT_CHARS {
            return Err(invalid("agent entry content is too long"));
        }
        if self.tool_calls.len() > AGENT_SESSION_MAX_TOOL_CALLS {
            return Err(invalid("agent entry has too many tool calls"));
        }
        for call in &self.tool_calls {
            if call.id.trim().is_empty() || call.id.len() > 256 {
                return Err(invalid("agent tool call identity is invalid"));
            }
            if call.name.trim().is_empty() || call.name.len() > 128 {
                return Err(invalid("agent tool call name is invalid"));
            }
        }
        if let Some(error) = &mut self.error {
            *error = error.trim().chars().take(2_000).collect();
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AgentSession {
    pub id: Uuid,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub entries: Vec<AgentSessionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AgentSessionSummary {
    pub id: Uuid,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub entry_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AgentSessionQuery {
    #[serde(default)]
    #[ts(optional = nullable)]
    pub q: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub limit: Option<u32>,
}

impl AgentSessionQuery {
    /// Validates bounded session list filters.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when the search text is too long.
    pub fn validate(&self) -> Result<(), DomainError> {
        if self
            .q
            .as_deref()
            .is_some_and(|q| q.chars().count() > AGENT_SESSION_MAX_QUERY_CHARS)
        {
            return Err(invalid("agent session query is too long"));
        }
        Ok(())
    }

    #[must_use]
    pub fn effective_limit(&self) -> u32 {
        self.limit.unwrap_or(50).clamp(1, 200)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AgentSessionPage {
    pub items: Vec<AgentSessionSummary>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AgentSessionPurge {
    pub removed_sessions: u64,
}

/// Normalizes one Agent session title.
///
/// # Errors
///
/// Returns [`DomainError::InvalidInput`] when the trimmed title is empty or too long.
pub fn normalize_session_title(value: &str) -> Result<String, DomainError> {
    let title = value.trim();
    if title.is_empty() || title.chars().count() > AGENT_SESSION_MAX_TITLE_CHARS {
        return Err(invalid("agent session title is invalid"));
    }
    Ok(title.to_owned())
}

fn invalid(message: &str) -> DomainError {
    DomainError::InvalidInput(message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_decision_requires_one_explicit_call_identity_and_content() {
        let decision = AgentSessionEntryDraft::ToolDecision {
            tool_call_id: " turn-1:tool:2 ".to_owned(),
            decision: AgentToolDecisionKind::Approved,
            content: " Allow export. ".to_owned(),
        }
        .normalize()
        .expect("decision");
        assert_eq!(
            decision,
            AgentSessionEntryDraft::ToolDecision {
                tool_call_id: "turn-1:tool:2".to_owned(),
                decision: AgentToolDecisionKind::Approved,
                content: "Allow export.".to_owned(),
            }
        );
        assert!(
            AgentSessionEntryDraft::ToolDecision {
                tool_call_id: " ".to_owned(),
                decision: AgentToolDecisionKind::Rejected,
                content: "No".to_owned(),
            }
            .normalize()
            .is_err()
        );
    }

    #[test]
    fn persisted_tool_call_requires_stable_identity() {
        let draft = AgentTurnUpdate {
            content: String::new(),
            tool_calls: vec![AgentToolCall {
                id: String::new(),
                name: "read_workspace".to_owned(),
                input: Value::Null,
                output: Value::Null,
                status: AgentToolCallStatus::Completed,
            }],
            expected_status: AgentTurnStatus::Streaming,
            status: AgentTurnStatus::Completed,
            error: None,
            metadata: None,
        };
        assert!(draft.normalize().is_err());
    }
}
