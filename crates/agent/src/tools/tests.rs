use std::sync::Arc;

use serde_json::{Value, json};

use super::catalog::{edit_project_schema, tool_catalog};
use super::{
    CapturedToolCallStatus, ToolKind, ToolLifecycleEvent, ToolState, build_confirmation_request,
    query_demo_evidence,
};
use crate::AgentToolHost;

#[derive(Debug)]
struct DeliveryHost;

#[async_trait::async_trait]
impl AgentToolHost for DeliveryHost {
    async fn read_workspace(&self, input: &Value) -> Result<Value, String> {
        if input.get("detail").and_then(Value::as_str) == Some("delivery") {
            return Ok(json!({
                "projectId": input["projectId"],
                "deliveryGate": {"ready": true},
                "latestExport": {"status": "completed", "availability": "present"},
            }));
        }
        Ok(json!({
            "workspace": {"projectId": "00000000-0000-4000-8000-000000000001"},
            "project": {"revision": 9},
        }))
    }

    async fn read_demo_evidence(&self, _input: &Value) -> Result<Value, String> {
        Ok(json!({"players":[],"rounds":[],"highlights":[]}))
    }

    async fn edit_project(&self, _input: Value) -> Result<Value, String> {
        Err("not used by this test host".to_owned())
    }

    async fn replace_story_timeline(&self, _input: Value) -> Result<Value, String> {
        Err("not used by this test host".to_owned())
    }
}

#[test]
fn consolidated_ten_tool_catalog_covers_every_domain_without_overlap() {
    let tools = tool_catalog();
    let names = tools.iter().map(|tool| tool.name).collect::<Vec<_>>();
    assert_eq!(
        names,
        vec![
            "read_workspace",
            "manage_demos",
            "read_demo_evidence",
            "manage_players_and_reviews",
            "manage_projects",
            "manage_media",
            "replace_story_timeline",
            "edit_project",
            "control_workspace_ui",
            "request_confirmation",
        ]
    );
}

#[test]
fn workspace_schema_defaults_to_summary_and_includes_delivery_and_reference() {
    let tool = tool_catalog()
        .into_iter()
        .find(|tool| tool.name == "read_workspace")
        .expect("workspace tool");
    let schema = &tool.parameters;

    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["detail"]["default"], "summary");
    assert_eq!(
        schema["properties"]["detail"]["enum"],
        json!([
            "summary",
            "markers",
            "timeline",
            "editing_reference",
            "assets",
            "recorded_clips",
            "change_history",
            "coverage",
            "delivery",
            "app_overview"
        ])
    );
    assert_eq!(
        schema["properties"]["topic"]["enum"],
        json!([
            "text",
            "caption",
            "transitions",
            "asset_clip",
            "demo_clip",
            "effects",
            "transform_keyframes",
            "speed_remap",
            "track_audio",
            "free_camera"
        ])
    );
    assert_eq!(schema["properties"]["trackIds"]["maxItems"], 16);
    assert_eq!(schema["properties"]["clipIds"]["maxItems"], 64);
}

#[test]
fn edit_project_schema_exposes_both_surgical_actions_and_atomic_operations() {
    let schema = edit_project_schema();
    let scopes = schema["properties"]["scope"]["oneOf"]
        .as_array()
        .expect("closed Project Patch scopes");
    assert_eq!(scopes.len(), 3);

    let operations = schema["properties"]["operations"]["items"]["oneOf"]
        .as_array()
        .expect("closed Project edit operations");
    let replace_markers = operations
        .iter()
        .find(|operation| operation["properties"]["op"]["const"] == "replace_markers")
        .expect("replace_markers schema");
    let marker_props = &replace_markers["properties"]["markers"]["items"]["properties"];
    for field in [
        "id", "time", "duration", "label", "color", "kind", "comment",
    ] {
        assert!(
            marker_props.get(field).is_some(),
            "missing EditorMarker field {field}"
        );
    }
}

#[test]
fn story_replan_schema_drops_camera_intent_bureaucracy() {
    let tool = tool_catalog()
        .into_iter()
        .find(|tool| tool.name == "replace_story_timeline")
        .expect("story replacement tool");
    let clip = &tool.parameters["properties"]["clips"]["items"];
    assert_eq!(
        clip["properties"]["cameraStyle"]["enum"],
        json!([
            "pov", "orbit", "dolly", "static", "tracking", "crane", "flyby", "free"
        ])
    );
    assert!(clip["properties"].get("cameraIntent").is_none());
    assert!(clip["properties"].get("rationale").is_none());
}

#[tokio::test]
async fn workspace_delivery_and_live_revision_are_captured_from_single_host() {
    let project_id = "00000000-0000-4000-8000-000000000001";
    let (state, mut lifecycle) = ToolState::new(Arc::new(DeliveryHost), "turn-delivery");
    let output = state
        .execute(
            ToolKind::ReadWorkspace,
            "read_workspace",
            json!({"projectId": project_id, "detail": "delivery"}),
        )
        .await
        .expect("authoritative Project delivery");

    assert_eq!(output["projectId"], project_id);
    assert_eq!(output["latestExport"]["availability"], "present");
    assert!(matches!(
        lifecycle.recv().await,
        Some(ToolLifecycleEvent::Started { ref name, .. }) if name == "read_workspace"
    ));
    assert!(matches!(
        lifecycle.recv().await,
        Some(ToolLifecycleEvent::Finished(ref call)) if call.name == "read_workspace"
    ));

    let live = state
        .execute(
            ToolKind::ReadWorkspace,
            "read_workspace",
            json!({"detail": "timeline"}),
        )
        .await
        .expect("live workspace");
    assert_eq!(live["project"]["revision"], 9);
}

#[test]
fn demo_evidence_query_resolves_player_name_and_supports_match_sections() {
    let analysis = json!({
        "series_demo_count": 2,
        "players": [
            {"steam_id":"niko-id","name":"NiKo","team":"B"},
            {"steam_id":"other-id","name":"Other","team":"A"}
        ],
        "rounds": [
            {"number":1,"winner":"CT","events":[{"kind":"kill","tick":120}]},
            {"number":2,"winner":"T","events":[]}
        ],
        "highlights": [
            {"id":"d1:one","demo_id":"11111111-1111-4111-8111-111111111111","player_id":"niko-id","kind":"one_tap","score":0.88,"start_tick":100},
            {"id":"d2:multi","demo_id":"22222222-2222-4222-8222-222222222222","player_id":"niko-id","kind":"multi_kill","score":0.95,"start_tick":200}
        ],
        "insights": {
            "round_economy": [{"round":1,"ct_value":4200}],
            "player_utility": [{"player_id":"niko-id","flashes":4}],
            "matchups": [{"a":"niko-id","b":"other-id","a_kills":5}]
        }
    });

    let result = query_demo_evidence(
        &analysis,
        &json!({
            "playerName":"niko",
            "kinds":["one_tap","multi_kill"],
            "maximumHighlights":1
        }),
    )
    .expect("targeted evidence");
    assert_eq!(result["highlights"][0]["id"], "d2:multi");

    let single_round = query_demo_evidence(
        &analysis,
        &json!({"section":"overview_and_rounds","round":1}),
    )
    .expect("single round events");
    assert_eq!(
        single_round["rounds"][0]["events"].as_array().map(Vec::len),
        Some(1)
    );
}

#[tokio::test]
async fn unified_confirmation_tool_gates_recording_export_and_external_actions() {
    for action in ["recording", "export"] {
        let result = build_confirmation_request(&json!({
            "action": action,
            "projectId": "11111111-1111-4111-8111-111111111111",
            "baseRevision": 1,
            "summary": "go"
        }))
        .expect("valid project confirmation");
        assert_eq!(result["status"], "requires_human_confirmation");
        assert_eq!(result["action"], action);
    }

    let (state, _lifecycle) = ToolState::new(Arc::new(DeliveryHost), "turn-ext-hitl");
    let output = state
        .execute(
            ToolKind::RequestConfirmation,
            "request_confirmation",
            json!({
                "action": "launch_cs2_playback",
                "demoId": "00000000-0000-4000-8000-000000000002",
                "round": 5,
                "summary": "在 CS2 中打开第 5 回合回放"
            }),
        )
        .await
        .expect("external confirmation");
    assert_eq!(output["status"], "requires_human_confirmation");
    assert_eq!(output["action"], "launch_cs2_playback");
    let calls = state.snapshot().await;
    assert_eq!(
        calls[0].status,
        CapturedToolCallStatus::AwaitingConfirmation
    );
}
