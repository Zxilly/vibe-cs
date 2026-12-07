use serde_json::{Value, json};

use super::{ToolDefinition, ToolKind};

pub(super) fn tool_catalog() -> Vec<ToolDefinition> {
    vec![
        definition(
            ToolKind::ReadWorkspace,
            "read_workspace",
            "Read live canonical Project context with progressive disclosure. Omit detail or use summary for status, counts, and marker-only refreshes; markers are exact when markersTruncated=false. Otherwise use detail='markers' to page exact markers without timeline tracks; follow nextOffset at the same revision before replacing the full list. Use detail='coverage' with clipIds/trackIds to inspect authored used tick windows and missing key events. Use detail='assets' to discover owned imported media, including unused music; narrow by name/kind or assetIds, and page with offset/maximumAssets. For creation shapes, use detail='editing_reference' with topic='text'/'caption'; before adding a transition, use topic='transitions'. Use detail='timeline' for existing placement, track, clip, effect, or setting fields. If an exact clipId is known, clipIds is required and its enclosing track must not be read. Use trackIds only for an explicitly whole-track scope, and omit selectors only for a deliberate whole-Project operation. Returns the current revision.",
            object_schema(
                json!({
                    "detail":{"type":"string","enum":["summary","markers","timeline","editing_reference","assets","coverage"],"default":"summary"},
                    "topic":{"type":"string","enum":["text","caption","transitions"]},
                    "name":{"type":"string","maxLength":256},
                    "kind":{"type":"string","maxLength":32},
                    "assetIds":{"type":"array","items":uuid_schema(),"minItems":1,"maxItems":64},
                    "maximumAssets":{"type":"integer","minimum":1,"maximum":64,"default":32},
                    "maximumMarkers":{"type":"integer","minimum":1,"maximum":64,"default":32},
                    "offset":{"type":"integer","minimum":0,"default":0},
                    "trackIds":{"type":"array","items":uuid_schema(),"minItems":1,"maxItems":16},
                    "clipIds":{"type":"array","items":uuid_schema(),"minItems":1,"maxItems":64}
                }),
                &[],
            ),
        ),
        definition(
            ToolKind::ReadDemoEvidence,
            "read_demo_evidence",
            "Query bounded verified Demo evidence supplied by the current workspace. For player-focused work, pass playerName or playerId; optionally narrow demoIds and kinds. Rows include captureBounds and compact keyEvents from MatchAnalysis. roundEndTick is the statistical result; recordableEndTick is the inclusive playback bound before nextRoundStartTick or verified demoEndTick. playerDeathTick remains a separate POV bound. Use these bounds for POV handles and keyEvents to choose the visible source slice without loading spatial trajectories; null means unavailable/no event. Returns stable highlight/demo IDs and at most maximumHighlights rows.",
            object_schema(
                json!({
                    "playerId":{"type":"string","minLength":1,"maxLength":64},
                    "playerName":{"type":"string","minLength":1,"maxLength":128},
                    "demoIds":{"type":"array","items":uuid_schema(),"maxItems":16},
                    "kinds":string_array_schema(32),
                    "maximumHighlights":{"type":"integer","minimum":1,"maximum":128}
                }),
                &[],
            ),
        ),
        definition(
            ToolKind::ReadCinematicContext,
            "read_cinematic_context",
            "Read bounded selected-round spatial replay evidence and camera feasibility for explicit highlight IDs. Ordinary POV boundary checks use read_demo_evidence captureBounds when available. recommendedCameraIntents lists the valid intents for recommendedCameraStyle; keep the intent consistent with the shot's purpose. Non-POV camera styles still require at least four target-player spatial samples inside the requested round-bounded capture handles.",
            object_schema(
                json!({"highlightIds": string_array_schema(64)}),
                &["highlightIds"],
            ),
        ),
        definition(
            ToolKind::ReadProjectDelivery,
            "read_project_delivery",
            "Read the authoritative Project Delivery Gate and latest export artifact, including its source Project revision, job status, file availability, size, duration, resolution, frame rate, and codecs when probing succeeds. matchesCurrentRevision is true only when that artifact was rendered from the current Project Head. Call this after recording or export completion. File metadata/revision can confirm export success, but cannot verify visible kills, title/subtitle content, or audio/video synchronization.",
            object_schema(json!({"projectId":uuid_schema()}), &["projectId"]),
        ),
        definition(
            ToolKind::ApplyProjectPatch,
            "apply_project_patch",
            "Apply a small revision-bound edit directly to the canonical Project. Before creating text/caption clips or transitions, read_workspace detail='editing_reference' with topic='text', 'caption', or 'transitions' for the exact fields. Adding a track uses insert_track; replace_track requires a fresh complete read and an explicitly requested change to that track. The host validates the Project Patch, holds the Agent edit lease, writes one undoable Change Group, and returns the new revision.",
            project_patch_schema(),
        ),
        definition(
            ToolKind::ReplaceStoryTimeline,
            "replace_story_timeline",
            "Atomically replan the entire story track. sourceInSeconds selects the start inside captured media (including pre-roll); sourceOut is sourceInSeconds+durationSeconds. Returned eventCoverage reports the half-open used interval and missing highlight events; explain intentional B-roll/replay omissions in rationale. This is an Agent-only high-level operation; the host allocates clip identities, canonicalizes verified highlight IDs, and commits one undoable Change Group. Each shot carries a purposeful camera intent, an HLAE camera style, a concrete rationale, and optional per-shot presentation. The host rejects mismatched intent/style pairs and non-POV cameras without four in-range spatial samples. Returned cameraDiagnostics reports automatic camera adjustments, remaining issue intervals, and unavailable map geometry; inspect these sampled geometric warnings and revise problematic shots without claiming an unchecked camera is clear.",
            replace_story_schema(),
        ),
        definition(
            ToolKind::RequestRecording,
            "request_project_recording",
            "Prepare a recording request for unrecorded or stale clips. This never starts recording; the human must explicitly confirm it in the UI.",
            execution_request_schema("clipIds"),
        ),
        definition(
            ToolKind::RequestExport,
            "request_project_export",
            "Prepare a final export request. This never starts export; the human must explicitly confirm it in the UI and the Delivery Gate must pass.",
            execution_request_schema("clipIds"),
        ),
    ]
}

fn definition(
    kind: ToolKind,
    name: &'static str,
    description: &'static str,
    parameters: Value,
) -> ToolDefinition {
    ToolDefinition {
        kind,
        name,
        description,
        parameters,
    }
}

pub(super) fn project_patch_schema() -> Value {
    object_schema(
        json!({
            "projectId": uuid_schema(),
            "baseRevision": {"type":"integer","minimum":1},
            "summary": {"type":"string","minLength":1,"maxLength":400},
            "scope": project_patch_scope_schema(),
            "operations": {
                "type":"array",
                "minItems":1,
                "maxItems":128,
                "items":project_edit_operation_schema()
            }
        }),
        &[
            "projectId",
            "baseRevision",
            "summary",
            "scope",
            "operations",
        ],
    )
}

fn project_patch_scope_schema() -> Value {
    json!({"oneOf":[
        object_schema(json!({"kind":{"const":"project"}}), &["kind"]),
        object_schema(
            json!({"kind":{"const":"track"},"track_id":uuid_schema()}),
            &["kind","track_id"],
        ),
        object_schema(
            json!({
                "kind":{"const":"time_range"},
                "start":{"type":"number","minimum":0},
                "end":{"type":"number","exclusiveMinimum":0}
            }),
            &["kind","start","end"],
        )
    ]})
}

fn project_edit_operation_schema() -> Value {
    let marker = object_schema(
        json!({
            "id":uuid_schema(),
            "time":{"type":"number","minimum":0},
            "label":{"type":"string","minLength":1,"maxLength":200},
            "color":{"type":"string","minLength":1,"maxLength":64}
        }),
        &["id", "time", "label", "color"],
    );
    json!({"oneOf":[
        object_schema(
            json!({"op":{"const":"rename_project"},"name":{"type":"string","minLength":1,"maxLength":200}}),
            &["op","name"],
        ),
        object_schema(
            json!({"op":{"const":"replace_settings"},"settings":{"type":"object"}}),
            &["op","settings"],
        ),
        object_schema(
            json!({"op":{"const":"replace_markers"},"markers":{"type":"array","maxItems":1024,"items":marker}}),
            &["op","markers"],
        ),
        object_schema(
            json!({
                "op":{"const":"insert_track"},
                "index":{"type":"integer","minimum":0},
                "track":{"type":"object"}
            }),
            &["op","index","track"],
        ),
        object_schema(
            json!({"op":{"const":"remove_track"},"track_id":uuid_schema()}),
            &["op","track_id"],
        ),
        object_schema(
            json!({"op":{"const":"replace_track"},"track_id":uuid_schema(),"track":{"type":"object"}}),
            &["op","track_id","track"],
        ),
        object_schema(
            json!({
                "op":{"const":"reorder_tracks"},
                "track_ids":{"type":"array","items":uuid_schema(),"maxItems":128}
            }),
            &["op","track_ids"],
        ),
        object_schema(
            json!({
                "op":{"const":"insert_clip"},
                "track_id":uuid_schema(),
                "index":{"type":"integer","minimum":0},
                "clip":{"type":"object"}
            }),
            &["op","track_id","index","clip"],
        ),
        object_schema(
            json!({"op":{"const":"remove_clip"},"clip_id":uuid_schema()}),
            &["op","clip_id"],
        ),
        object_schema(
            json!({"op":{"const":"replace_clip"},"clip_id":uuid_schema(),"clip":{"type":"object"}}),
            &["op","clip_id","clip"],
        ),
        object_schema(
            json!({
                "op":{"const":"move_clip"},
                "clip_id":uuid_schema(),
                "to_track_id":uuid_schema(),
                "index":{"type":"integer","minimum":0}
            }),
            &["op","clip_id","to_track_id","index"],
        ),
        object_schema(
            json!({
                "op":{"const":"replace_track_clips"},
                "track_id":uuid_schema(),
                "clips":{"type":"array","items":{"type":"object"},"maxItems":1024}
            }),
            &["op","track_id","clips"],
        )
    ]})
}

fn replace_story_schema() -> Value {
    object_schema(
        json!({
            "projectId": uuid_schema(),
            "baseRevision": {"type":"integer","minimum":1},
            "summary": {"type":"string","minLength":1,"maxLength":400},
            "clips": {
                "type":"array",
                "minItems":1,
                "maxItems":64,
                "items": {
                    "type":"object",
                    "additionalProperties":false,
                    "properties":{
                        "name":{"type":"string","minLength":1,"maxLength":200},
                        "demoId":uuid_schema(),
                        "highlightId":{"type":["string","null"],"maxLength":200},
                        "playerId":{"type":"string","pattern":"^[0-9]{17}$"},
                        "startTick":{"type":"integer","minimum":0},
                        "endTick":{"type":"integer","minimum":1},
                        "preRollSeconds":{"type":"number","minimum":0,"maximum":30},
                        "postRollSeconds":{"type":"number","minimum":0,"maximum":30},
                        "durationSeconds":{"type":"number","exclusiveMinimum":0,"maximum":120},
                        "sourceInSeconds":{"type":"number","minimum":0,"default":0,"description":"Offset into recorded Capture (including pre-roll). The used source range is [sourceInSeconds, sourceInSeconds+durationSeconds), independent of the wider Capture window."},
                        "cameraStyle":{"type":"string","enum":["pov","orbit","dolly","static","tracking","crane","flyby"]},
                        "cameraIntent":{"type":"string","enum":["player_pov","establish_location","follow_entry","reveal_duel","hold_crossfire","rise_after_climax","transition_through_space"]},
                        "rationale":{"type":"string","minLength":8,"maxLength":500},
                        "presentation":recording_presentation_schema()
                    },
                    "required":["name","demoId","playerId","startTick","endTick","durationSeconds","cameraStyle","cameraIntent","rationale"]
                }
            }
        }),
        &["projectId", "baseRevision", "summary", "clips"],
    )
}

fn recording_presentation_schema() -> Value {
    object_schema(
        json!({
            "cameraFov":{"type":"number","minimum":60,"maximum":140},
            "viewmodelFov":{"type":"number","minimum":54,"maximum":68},
            "flashAlpha":{"type":"integer","minimum":0,"maximum":255},
            "showHud":{"type":"boolean"},
            "showRadar":{"type":"boolean"},
            "voice":{"type":"string","enum":["all_players","muted","target_only"]}
        }),
        &[
            "cameraFov",
            "viewmodelFov",
            "flashAlpha",
            "showHud",
            "showRadar",
            "voice",
        ],
    )
}

fn execution_request_schema(ids_key: &str) -> Value {
    object_schema(
        json!({
            "projectId": uuid_schema(),
            "baseRevision":{"type":"integer","minimum":1},
            ids_key: string_array_schema(64),
            "summary":{"type":"string","minLength":1,"maxLength":400}
        }),
        &["projectId", "baseRevision", "summary"],
    )
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "tool schemas are constructed inline and moved into the returned JSON value"
)]
fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type":"object",
        "additionalProperties":false,
        "properties":properties,
        "required":required,
    })
}

fn string_array_schema(maximum: usize) -> Value {
    json!({
        "type":"array",
        "items":{"type":"string","minLength":1,"maxLength":200},
        "maxItems":maximum,
    })
}

fn uuid_schema() -> Value {
    json!({"type":"string","format":"uuid"})
}
