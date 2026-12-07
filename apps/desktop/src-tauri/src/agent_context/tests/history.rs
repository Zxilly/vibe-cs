use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{
    AgentSession, AgentSessionEntry, AgentToolCall, AgentToolCallStatus, AgentToolDecisionKind,
    AgentTurnStatus,
};

use super::{assistant, user};
use crate::agent_context::model_history;

#[test]
fn history_is_built_from_durable_entries_and_excludes_the_active_request() {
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
                "已经导出。",
                vec![AgentToolCall {
                    id: "tool-1".to_owned(),
                    name: "read_project_delivery".to_owned(),
                    input: json!({"projectId":Uuid::new_v4()}),
                    output: json!({"status":"completed","revision":7}),
                    status: AgentToolCallStatus::Completed,
                }],
            ),
            AgentSessionEntry::ToolDecision {
                id: Uuid::new_v4(),
                at: Utc::now(),
                tool_call_id: "tool-1".to_owned(),
                decision: AgentToolDecisionKind::Approved,
                content: "接受交付".to_owned(),
            },
            AgentSessionEntry::ToolDecision {
                id: Uuid::new_v4(),
                at: Utc::now(),
                tool_call_id: format!("delivery:{}", Uuid::from_u128(99)),
                decision: AgentToolDecisionKind::Rejected,
                content: "需要调整开场".to_owned(),
            },
            user("现在优化开场"),
            assistant(active_request, AgentTurnStatus::Streaming, "", Vec::new()),
        ],
    };

    let history = model_history(&session, active_request).expect("model history");

    assert_eq!(history.len(), 4);
    assert_eq!(history[0].content, "先检查交付");
    assert!(history[1].content.contains("prior_turn_tool_evidence"));
    assert!(history[1].content.contains("read_project_delivery"));
    assert!(history[2].content.contains("human_tool_decision"));
    assert!(history[3].content.contains("human_delivery_review"));
    assert!(history[3].content.contains("changes_requested"));
    assert!(
        history
            .iter()
            .all(|message| !message.content.contains("现在优化开场"))
    );
}

#[test]
fn cancelled_turn_retains_completed_tool_evidence_for_continuation() {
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
                    name: "apply_project_patch".to_owned(),
                    input: json!({"summary":"调整开场"}),
                    output: json!({"revision":8}),
                    status: AgentToolCallStatus::Completed,
                }],
            ),
            user("继续整理结尾"),
            assistant(active_request, AgentTurnStatus::Streaming, "", Vec::new()),
        ],
    };

    let history = model_history(&session, active_request).expect("model history");
    assert_eq!(history.len(), 2);
    let evidence: Value = serde_json::from_str(&history[1].content).expect("tool evidence");
    assert_eq!(evidence["tool_calls"][0]["id"], "completed-opening-edit");
    assert_eq!(evidence["tool_calls"][0]["result"]["projectRevision"], 8);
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
