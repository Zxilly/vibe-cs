use chrono::Utc;
use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::{
    AgentSession, AgentSessionEntry, AgentToolCall, AgentToolCallStatus, AgentToolDecisionKind,
    AgentTurnStatus,
};

use super::{assistant, user};
use crate::agent_context::model_history;

#[test]
fn history_preserves_natural_user_and_assistant_roles_and_excludes_active_request() {
    let previous_request = Uuid::new_v4();
    let active_request = Uuid::new_v4();
    let session = AgentSession {
        id: Uuid::new_v4(),
        title: "NiKo montage".to_owned(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        entries: vec![
            user("先检查交付"),
            assistant(
                previous_request,
                AgentTurnStatus::Completed,
                "已经检查完毕。",
                vec![AgentToolCall {
                    id: "tool-1".to_owned(),
                    name: "read_workspace".to_owned(),
                    input: json!({"projectId": Uuid::new_v4(), "detail": "delivery"}),
                    output: json!({"status": "completed", "revision": 7}),
                    status: AgentToolCallStatus::Completed,
                }],
            ),
            AgentSessionEntry::ToolDecision {
                id: Uuid::new_v4(),
                at: Utc::now(),
                tool_call_id: "tool-1".to_owned(),
                decision: AgentToolDecisionKind::Approved,
                content: "允许导出".to_owned(),
            },
            user("现在优化开场"),
            assistant(active_request, AgentTurnStatus::Streaming, "", Vec::new()),
        ],
    };

    let history = model_history(&session, active_request).expect("model history");

    assert_eq!(history.len(), 3);
    assert_eq!(history[0].role, "user");
    assert_eq!(history[0].content, "先检查交付");
    assert_eq!(history[1].role, "assistant");
    assert!(history[1].content.contains("已经检查完毕。"));
    assert!(history[1].content.contains("read_workspace"));
    assert_eq!(history[2].role, "user");
    assert!(history[2].content.contains("approved"));
    assert!(
        history
            .iter()
            .all(|message| !message.content.contains("现在优化开场"))
    );
}

#[test]
fn cancelled_turn_retains_completed_tool_evidence_in_assistant_role() {
    let active_request = Uuid::new_v4();
    let session = AgentSession {
        id: Uuid::new_v4(),
        title: "Stopped editing".to_owned(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        entries: vec![
            user("调整开场并整理结尾"),
            assistant(
                Uuid::new_v4(),
                AgentTurnStatus::Cancelled,
                "开场已经调整。",
                vec![AgentToolCall {
                    id: "completed-opening-edit".to_owned(),
                    name: "edit_project".to_owned(),
                    input: json!({"summary": "调整开场"}),
                    output: json!({"revision": 8}),
                    status: AgentToolCallStatus::Completed,
                }],
            ),
            user("继续整理结尾"),
            assistant(active_request, AgentTurnStatus::Streaming, "", Vec::new()),
        ],
    };

    let history = model_history(&session, active_request).expect("model history");
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].role, "assistant");
    assert!(history[1].content.contains("completed-opening-edit"));
    assert!(history[1].content.contains("\"projectRevision\":8"));
}

#[test]
fn missing_active_turn_is_rejected_instead_of_replaying_ambiguous_history() {
    let session = AgentSession {
        id: Uuid::new_v4(),
        title: "Agent".to_owned(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        entries: vec![user("hello")],
    };

    let error = model_history(&session, Uuid::new_v4()).expect_err("missing active turn");
    assert!(error.contains("active turn"));
}
