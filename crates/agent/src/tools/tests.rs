use std::sync::Arc;

use serde_json::{Value, json};

use super::catalog::{project_patch_schema, tool_catalog};
use super::{
    CapturedToolCallStatus, ToolKind, ToolLifecycleEvent, ToolState, confirmation_request,
    query_demo_evidence,
};
use crate::AgentToolHost;

#[derive(Debug)]
struct DeliveryHost;

#[async_trait::async_trait]
impl AgentToolHost for DeliveryHost {
    async fn read_workspace(&self, _input: &Value) -> Result<Value, String> {
        Ok(json!({
            "workspace":{"projectId":"00000000-0000-4000-8000-000000000001"},
            "project":{"revision":9},
        }))
    }

    async fn read_cinematic_context(&self, _highlight_ids: &[String]) -> Result<Value, String> {
        Ok(json!({"scenes":[]}))
    }

    async fn read_demo_evidence(&self, _input: &Value) -> Result<Value, String> {
        Ok(json!({"players":[],"rounds":[],"highlights":[]}))
    }

    async fn read_project_delivery(&self, input: &Value) -> Result<Value, String> {
        Ok(json!({
            "projectId":input["projectId"],
            "deliveryGate":{"ready":true},
            "latestExport":{"status":"completed","availability":"present"},
        }))
    }

    async fn apply_project_patch(&self, _input: Value) -> Result<Value, String> {
        Err("not used by this test host".to_owned())
    }

    async fn replace_story_timeline(&self, _input: Value) -> Result<Value, String> {
        Err("not used by this test host".to_owned())
    }
}

#[test]
fn current_catalog_has_one_project_edit_path() {
    let names = tool_catalog()
        .into_iter()
        .map(|tool| tool.name)
        .collect::<Vec<_>>();
    assert!(names.contains(&"apply_project_patch"));
    assert!(names.contains(&"replace_story_timeline"));
    assert!(
        !names
            .iter()
            .any(|name| name.contains("agent_plan") || name.contains("editor"))
    );
}

#[test]
fn workspace_schema_defaults_to_summary_and_allows_targeted_timeline_detail() {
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
            "coverage"
        ])
    );
    assert_eq!(
        schema["properties"]["topic"]["enum"],
        json!(["text", "caption", "transitions"])
    );
    assert!(tool.description.contains("marker-only refreshes"));
    assert!(tool.description.contains("markersTruncated=false"));
    assert_eq!(schema["properties"]["trackIds"]["maxItems"], 16);
    assert_eq!(schema["properties"]["clipIds"]["maxItems"], 64);
}

#[test]
fn project_patch_schema_exposes_the_closed_scope_and_edit_vocabulary() {
    let schema = project_patch_schema();
    let scopes = schema["properties"]["scope"]["oneOf"]
        .as_array()
        .expect("closed Project Patch scopes");
    assert_eq!(scopes.len(), 3);
    assert!(
        scopes
            .iter()
            .any(|scope| scope["properties"]["kind"]["const"] == "project")
    );

    let operations = schema["properties"]["operations"]["items"]["oneOf"]
        .as_array()
        .expect("closed Project edit operations");
    let replace_markers = operations
        .iter()
        .find(|operation| operation["properties"]["op"]["const"] == "replace_markers")
        .expect("replace_markers schema");
    assert_eq!(replace_markers["additionalProperties"], false);
    assert_eq!(
        replace_markers["properties"]["markers"]["items"]["required"],
        json!(["id", "time", "label", "color"])
    );
}

#[test]
fn demo_evidence_schema_exposes_targeted_bounded_queries() {
    let schema = tool_catalog()
        .into_iter()
        .find(|tool| tool.name == "read_demo_evidence")
        .expect("Demo evidence tool")
        .parameters;
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["maximumHighlights"]["maximum"], 128);
    assert_eq!(schema["properties"]["demoIds"]["maxItems"], 16);
    assert_eq!(schema["required"], json!([]));
}

#[test]
fn story_replan_schema_keeps_purposeful_complex_hlae_shots() {
    let tool = tool_catalog()
        .into_iter()
        .find(|tool| tool.name == "replace_story_timeline")
        .expect("story replacement tool");
    let clip = &tool.parameters["properties"]["clips"]["items"];
    assert_eq!(clip["properties"]["sourceInSeconds"]["minimum"], 0);
    assert_eq!(clip["properties"]["sourceInSeconds"]["default"], 0);

    assert_eq!(
        clip["properties"]["cameraStyle"]["enum"],
        json!([
            "pov", "orbit", "dolly", "static", "tracking", "crane", "flyby"
        ])
    );
    assert_eq!(
        clip["properties"]["cameraIntent"]["enum"],
        json!([
            "player_pov",
            "establish_location",
            "follow_entry",
            "reveal_duel",
            "hold_crossfire",
            "rise_after_climax",
            "transition_through_space"
        ])
    );
    assert!(clip["required"].as_array().is_some_and(|required| {
        required.contains(&json!("cameraIntent")) && required.contains(&json!("rationale"))
    }));
    assert_eq!(
        clip["properties"]["presentation"]["additionalProperties"],
        false
    );
    assert_eq!(
        clip["properties"]["presentation"]["properties"]["voice"]["enum"],
        json!(["all_players", "muted", "target_only"])
    );
    assert!(tool.description.contains("HLAE camera style"));
}

#[test]
fn project_delivery_schema_requires_one_exact_project() {
    let schema = tool_catalog()
        .into_iter()
        .find(|tool| tool.name == "read_project_delivery")
        .expect("Project delivery tool")
        .parameters;
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], json!(["projectId"]));
    assert_eq!(schema["properties"]["projectId"]["format"], "uuid");
}

#[tokio::test]
async fn project_delivery_is_captured_from_the_single_host_runtime() {
    let project_id = "00000000-0000-4000-8000-000000000001";
    let (state, mut lifecycle) = ToolState::new(Arc::new(DeliveryHost), "turn-delivery");
    let output = state
        .execute(
            ToolKind::ReadProjectDelivery,
            "read_project_delivery",
            json!({"projectId":project_id}),
        )
        .await
        .expect("authoritative Project delivery");

    assert_eq!(output["projectId"], project_id);
    assert_eq!(output["latestExport"]["availability"], "present");
    assert!(matches!(
        lifecycle.recv().await,
        Some(ToolLifecycleEvent::Started { ref name, .. })
            if name == "read_project_delivery"
    ));
    assert!(matches!(
        lifecycle.recv().await,
        Some(ToolLifecycleEvent::Finished(ref call))
            if call.name == "read_project_delivery"
    ));
    let calls = state.snapshot().await;
    assert_eq!(calls[0].status, CapturedToolCallStatus::Completed);
    assert_eq!(calls[0].output["deliveryGate"]["ready"], true);
}

#[tokio::test]
async fn workspace_reads_the_live_host_after_a_same_turn_edit() {
    let (state, _lifecycle) = ToolState::new(Arc::new(DeliveryHost), "turn-workspace");
    let output = state
        .execute(
            ToolKind::ReadWorkspace,
            "read_workspace",
            json!({"detail":"timeline"}),
        )
        .await
        .expect("live workspace");

    assert_eq!(output["project"]["revision"], 9);
}

#[test]
fn demo_evidence_query_resolves_player_name_and_returns_top_matching_events() {
    let analysis = json!({
        "series_demo_count": 2,
        "players": [
            {"steam_id":"niko-id","name":"NiKo","team":"B"},
            {"steam_id":"other-id","name":"Other","team":"A"}
        ],
        "rounds": [{"round":1}],
        "highlights": [
            {"id":"d1:one","demo_id":"11111111-1111-4111-8111-111111111111","player_id":"niko-id","kind":"one_tap","score":0.88,"start_tick":100},
            {"id":"d2:multi","demo_id":"22222222-2222-4222-8222-222222222222","player_id":"niko-id","kind":"multi_kill","score":0.95,"start_tick":200},
            {"id":"d1:fail","demo_id":"11111111-1111-4111-8111-111111111111","player_id":"niko-id","kind":"fail","score":0.5,"start_tick":300},
            {"id":"d1:other","demo_id":"11111111-1111-4111-8111-111111111111","player_id":"other-id","kind":"one_tap","score":0.99,"start_tick":400}
        ],
        "insights": {"large":"unused"}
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

    assert_eq!(result["players"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["highlights"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["highlights"][0]["id"], "d2:multi");
    assert_eq!(result["rounds"], json!([]));
    assert_eq!(result["insights"], Value::Null);
    assert_eq!(result["evidence_query"]["matched_highlight_count"], 2);
    assert_eq!(result["evidence_query"]["returned_highlight_count"], 1);
    assert_eq!(result["evidence_query"]["truncated"], true);
    let with_id = query_demo_evidence(
        &analysis,
        &json!({"playerId":"niko-id","playerName":"NiKo","kinds":["one_tap","multi_kill"],"maximumHighlights":1}),
    ).expect("consistent ID and name are valid query filters");
    assert_eq!(with_id["highlights"], result["highlights"]);
    assert!(
        query_demo_evidence(
            &analysis,
            &json!({"playerId":"other-id","playerName":"NiKo"})
        )
        .is_err()
    );
    assert!(
        query_demo_evidence(&analysis, &json!({"playerId":"niko-id","playerName":""})).is_err()
    );
}

#[test]
fn unfiltered_demo_evidence_is_still_bounded() {
    let highlights = (0..200)
        .map(|index| json!({"id":format!("h-{index}"),"score":index}))
        .collect::<Vec<_>>();
    let result = query_demo_evidence(
        &json!({"players":[],"rounds":[],"highlights":highlights,"insights":null}),
        &json!({}),
    )
    .expect("bounded evidence");

    assert_eq!(result["highlights"].as_array().map(Vec::len), Some(64));
    assert_eq!(result["evidence_query"]["matched_highlight_count"], 200);
    assert_eq!(result["evidence_query"]["truncated"], true);
}

#[test]
fn recording_and_export_are_confirmation_only() {
    for kind in ["recording", "export"] {
        let result = confirmation_request(
            kind,
            &json!({
                "projectId":"11111111-1111-4111-8111-111111111111",
                "baseRevision":1,
                "summary":"go"
            }),
        )
        .expect("valid request");
        assert_eq!(result["status"], "requires_human_confirmation");
    }
}

#[tokio::test]
async fn confirmation_tool_has_one_stable_started_and_finished_identity() {
    let (state, mut lifecycle) = ToolState::new(Arc::new(DeliveryHost), "turn-hitl");
    state
        .execute(
            ToolKind::RequestExport,
            "request_project_export",
            json!({
                "projectId":"00000000-0000-4000-8000-000000000001",
                "baseRevision":1
            }),
        )
        .await
        .expect("confirmation request");
    let calls = state.snapshot().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].id, "turn-hitl:tool:1");
    assert_eq!(
        calls[0].status,
        CapturedToolCallStatus::AwaitingConfirmation
    );
    assert!(matches!(
        lifecycle.recv().await,
        Some(ToolLifecycleEvent::Started { ref id, .. }) if id == "turn-hitl:tool:1"
    ));
    assert!(matches!(
        lifecycle.recv().await,
        Some(ToolLifecycleEvent::Finished(_))
    ));
}
