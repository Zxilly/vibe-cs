use serde_json::{Value, json};

use super::{ToolDefinition, ToolKind};

#[expect(
    clippy::too_many_lines,
    reason = "single authoritative 10-tool Agent catalog keeping all schemas co-located and auditable"
)]
pub(super) fn tool_catalog() -> Vec<ToolDefinition> {
    vec![
        definition(
            ToolKind::ReadWorkspace,
            "read_workspace",
            "Read live Project or App state with progressive disclosure. Omit detail or use summary for status, counts, and marker-only refreshes; markers are exact when markersTruncated=false. Use detail='app_overview' when outside a Project or to check global Demo/Project counts. Use detail='markers' to page exact markers without timeline tracks. Use detail='coverage' with clipIds/trackIds to inspect used tick windows and missing key events. Use detail='delivery' to inspect the Project Delivery Gate, latest export MP4, and optional includeOutputs/includeActivities/includeEnvironment. Use detail='assets' to discover owned and global imported media; detail='recorded_clips' for HLAE recorded takes; detail='change_history' for undo Change Groups. For creation shapes, use detail='editing_reference' with topic='text'/'caption'/'transitions'/'asset_clip'/'demo_clip'/'effects'/'transform_keyframes'/'speed_remap'/'track_audio'/'free_camera'. Use detail='timeline' with narrow clipIds or trackIds for existing editable fields. Returns the current revision.",
            object_schema(
                json!({
                    "projectId":uuid_schema(),
                    "detail":{"type":"string","enum":["summary","markers","timeline","editing_reference","assets","recorded_clips","change_history","coverage","delivery","app_overview"],"default":"summary"},
                    "topic":{"type":"string","enum":["text","caption","transitions","asset_clip","demo_clip","effects","transform_keyframes","speed_remap","track_audio","free_camera"]},
                    "name":{"type":"string","maxLength":256},
                    "kind":{"type":"string","maxLength":32},
                    "assetIds":{"type":"array","items":uuid_schema(),"minItems":1,"maxItems":64},
                    "maximumAssets":{"type":"integer","minimum":1,"maximum":64,"default":32},
                    "maximumMarkers":{"type":"integer","minimum":1,"maximum":64,"default":32},
                    "offset":{"type":"integer","minimum":0,"default":0},
                    "trackIds":{"type":"array","items":uuid_schema(),"minItems":1,"maxItems":16},
                    "clipIds":{"type":"array","items":uuid_schema(),"minItems":1,"maxItems":64},
                    "includeOutputs":{"type":"boolean","default":false},
                    "includeActivities":{"type":"boolean","default":false},
                    "includeEnvironment":{"type":"boolean","default":false}
                }),
                &[],
            ),
        ),
        definition(
            ToolKind::ManageDemos,
            "manage_demos",
            "Operate the CS2 Demo library, watch folders, Steam Match History, Demo analysis runs, tactical AI reviews, and CS2 cosmetic plans. Actions: 'list_demos', 'get_demo', 'list_maps', 'watch_status', 'rescan_watch_dirs', 'import_demo_paths', 'scan_directory', 'update_demo', 'list_steam_matches', 'sync_steam_matches', 'download_steam_match', 'list_active_downloads', 'cancel_steam_download', 'start_analysis', 'analysis_status', 'cancel_analysis', 'generate_tactical_review', 'search_cosmetics', 'inspect_demo_cosmetics', 'list_cosmetic_plans', 'save_cosmetic_plan', 'delete_cosmetic_plan'.",
            object_schema(
                json!({
                    "action":{"type":"string","enum":["list_demos","get_demo","list_maps","watch_status","rescan_watch_dirs","import_demo_paths","scan_directory","update_demo","list_steam_matches","sync_steam_matches","download_steam_match","list_active_downloads","cancel_steam_download","start_analysis","analysis_status","cancel_analysis","generate_tactical_review","search_cosmetics","inspect_demo_cosmetics","list_cosmetic_plans","save_cosmetic_plan","delete_cosmetic_plan"]},
                    "demoId":uuid_schema(),
                    "runId":uuid_schema(),
                    "planId":uuid_schema(),
                    "jobId":uuid_schema(),
                    "tagId":uuid_schema(),
                    "search":{"type":"string","maxLength":200},
                    "map":{"type":"string","maxLength":64},
                    "status":{"type":"string","maxLength":32},
                    "matchSource":{"type":"string","maxLength":64},
                    "favorited":{"type":"boolean"},
                    "sort":{"type":"string","maxLength":32},
                    "page":{"type":"integer","minimum":1,"default":1},
                    "pageSize":{"type":"integer","minimum":1,"maximum":100,"default":20},
                    "paths":{"type":"array","items":{"type":"string","minLength":1,"maxLength":1024},"maxItems":64},
                    "directory":{"type":"string","maxLength":1024},
                    "displayName":{"type":"string","maxLength":200},
                    "notes":{"type":"string","maxLength":2000},
                    "steamId":{"type":"string","maxLength":64},
                    "matchId":{"type":"string","maxLength":128},
                    "sharecode":{"type":"string","maxLength":128},
                    "scope":{"type":"string","enum":["match","player","highlights"]},
                    "playerId":{"type":"string","maxLength":64},
                    "highlightIds":string_array_schema(32),
                    "tone":{"type":"string","enum":["coach","analyst","caster"]},
                    "name":{"type":"string","maxLength":200},
                    "patches":{"type":"array","items":{"type":"object"},"maxItems":128}
                }),
                &["action"],
            ),
        ),
        definition(
            ToolKind::ReadDemoEvidence,
            "read_demo_evidence",
            "Query verified CS2 Demo evidence, spatial trajectories, and 3D camera diagnostics. Default section='highlights' returns highlights with captureBounds and keyEvents (recordableEndTick is the inclusive playback bound; playerDeathTick is the ordinary POV bound). Use section='overview_and_rounds' for scoreboard and round history (pass round for full events), 'economy_and_utility' for buys and utility, 'duels_and_events' for matchups and kills, 'heatmap' for positional kill/death heatmaps, 'cinematic_scenes' (with highlightIds) for spatial replay samples before non-POV cameras, 'round_spatial' (with demoId + round + optional playerId/startTick/endTick) for 3D coordinates, or 'clip_camera_preview' (with projectId + clipId) for map-geometry occlusion diagnostics.",
            object_schema(
                json!({
                    "section":{"type":"string","enum":["highlights","overview_and_rounds","economy_and_utility","duels_and_events","heatmap","cinematic_scenes","round_spatial","clip_camera_preview"],"default":"highlights"},
                    "demoId":uuid_schema(),
                    "demoIds":{"type":"array","items":uuid_schema(),"maxItems":16},
                    "projectId":uuid_schema(),
                    "clipId":uuid_schema(),
                    "highlightIds":string_array_schema(64),
                    "round":{"type":"integer","minimum":1,"maximum":128},
                    "playerId":{"type":"string","minLength":1,"maxLength":64},
                    "playerName":{"type":"string","minLength":1,"maxLength":128},
                    "startTick":{"type":"integer","minimum":0},
                    "endTick":{"type":"integer","minimum":1},
                    "kinds":string_array_schema(32),
                    "maximumHighlights":{"type":"integer","minimum":1,"maximum":128},
                    "team":{"type":"string","maxLength":32},
                    "eventKind":{"type":"string","maxLength":32}
                }),
                &[],
            ),
        ),
        definition(
            ToolKind::ManagePlayersAndReviews,
            "manage_players_and_reviews",
            "Query cross-demo Player Directory, Player Profiles, two-player comparisons, 5-player Lineups, and manage user Review Tags, favorites, and coaching comments on Demos, Rounds, and Players.",
            object_schema(
                json!({
                    "action":{"type":"string","enum":["list_players","player_profile","player_matches","player_maps","compare_players","player_heatmap","list_lineups","lineup_maps","list_tags","create_tag","update_tag","delete_tag","get_metadata","set_metadata","batch_demo_metadata"]},
                    "targetKind":{"type":"string","enum":["demo","round","player"]},
                    "demoId":uuid_schema(),
                    "demoIds":{"type":"array","items":uuid_schema(),"maxItems":64},
                    "round":{"type":"integer","minimum":1,"maximum":128},
                    "steamId":{"type":"string","maxLength":64},
                    "leftSteamId":{"type":"string","maxLength":64},
                    "rightSteamId":{"type":"string","maxLength":64},
                    "lineupId":{"type":"string","maxLength":128},
                    "tagId":uuid_schema(),
                    "name":{"type":"string","maxLength":100},
                    "color":{"type":"string","maxLength":32},
                    "favorited":{"type":"boolean"},
                    "comment":{"type":"string","maxLength":4000},
                    "tagIds":{"type":"array","items":uuid_schema(),"maxItems":32},
                    "addTagIds":{"type":"array","items":uuid_schema(),"maxItems":32},
                    "removeTagIds":{"type":"array","items":uuid_schema(),"maxItems":32},
                    "search":{"type":"string","maxLength":200},
                    "map":{"type":"string","maxLength":64},
                    "minMatches":{"type":"integer","minimum":1},
                    "sort":{"type":"string","maxLength":32},
                    "page":{"type":"integer","minimum":1,"default":1},
                    "pageSize":{"type":"integer","minimum":1,"maximum":100,"default":20}
                }),
                &["action"],
            ),
        ),
        definition(
            ToolKind::ManageProjects,
            "manage_projects",
            "Manage Projects and workspace production services: 'list_projects', 'create_project' (creates a canonical Project with optional sourceDemoIds/width/height/fps and activates it in this turn), 'get_project', 'revert_change_group' (undo a specific Change Group ID), 'create_nested_sequence', 'refresh_nested_sequence', 'create_multicam', 'switch_multicam_angle', 'render_preview', 'clear_render_previews', 'list_outputs', 'list_activities', 'check_environment'.",
            object_schema(
                json!({
                    "action":{"type":"string","enum":["list_projects","create_project","get_project","revert_change_group","create_nested_sequence","refresh_nested_sequence","create_multicam","switch_multicam_angle","render_preview","clear_render_previews","list_outputs","list_activities","check_environment"]},
                    "projectId":uuid_schema(),
                    "baseRevision":{"type":"integer","minimum":1},
                    "name":{"type":"string","maxLength":200},
                    "sourceDemoIds":{"type":"array","items":uuid_schema(),"maxItems":12},
                    "width":{"type":"integer","minimum":320,"maximum":7680,"default":1920},
                    "height":{"type":"integer","minimum":240,"maximum":4320,"default":1080},
                    "fps":{"type":"integer","minimum":12,"maximum":240,"default":60},
                    "changeGroupId":uuid_schema(),
                    "clipIds":{"type":"array","items":uuid_schema(),"maxItems":128},
                    "clipId":uuid_schema(),
                    "assetIds":{"type":"array","items":uuid_schema(),"maxItems":16},
                    "syncMethod":{"type":"string","enum":["timecode","audio","marker"]},
                    "markerLabel":{"type":"string","maxLength":120},
                    "switchAudio":{"type":"boolean"},
                    "groupId":uuid_schema(),
                    "angle":{"type":"integer","minimum":0,"maximum":15},
                    "timelineTime":{"type":"number","minimum":0},
                    "startSeconds":{"type":"number","minimum":0},
                    "endSeconds":{"type":"number","exclusiveMinimum":0},
                    "kind":{"type":"string","maxLength":32},
                    "search":{"type":"string","maxLength":200},
                    "page":{"type":"integer","minimum":1,"default":1},
                    "pageSize":{"type":"integer","minimum":1,"maximum":100,"default":20}
                }),
                &["action"],
            ),
        ),
        definition(
            ToolKind::ManageMedia,
            "manage_media",
            "Operate Media Library and Music/Audio Intelligence: 'import_local_media', 'analyze_music_beats' (BPM, beats, energy sections, recommended cuts), 'preview_beat_alignment', 'extract_audio', 'set_asset_markers', 'generate_proxy', 'cleanup_proxies', 'relink_media'.",
            object_schema(
                json!({
                    "action":{"type":"string","enum":["import_local_media","analyze_music_beats","preview_beat_alignment","extract_audio","set_asset_markers","generate_proxy","cleanup_proxies","relink_media"]},
                    "projectId":uuid_schema(),
                    "assetId":uuid_schema(),
                    "path":{"type":"string","maxLength":1024},
                    "copyIntoManagedStorage":{"type":"boolean","default":true},
                    "startSeconds":{"type":"number","minimum":0},
                    "endSeconds":{"type":"number","exclusiveMinimum":0},
                    "clipDurations":{"type":"array","items":{"type":"number","exclusiveMinimum":0},"maxItems":128},
                    "markers":{"type":"array","maxItems":256,"items":editor_marker_schema()}
                }),
                &["action"],
            ),
        ),
        definition(
            ToolKind::ReplaceStoryTimeline,
            "replace_story_timeline",
            "Atomically plan or replace the Story track from CS2 Demo shots in one undoable Change Group, automatically reusing compatible recorded Takes. sourceInSeconds selects the offset inside captured media (including preRollSeconds). Supports HLAE cameraStyle ('pov','orbit','dolly','static','tracking','crane','flyby', or 'free' with >=2 cameraKeys), victimPov=true for deathcam perspectives, and optional per-shot presentation. Non-POV observer cameras require >=4 target-player spatial samples in the round.",
            replace_story_schema(),
        ),
        definition(
            ToolKind::EditProject,
            "edit_project",
            "Edit the canonical Project in one validated, undoable Change Group. Either pass a surgical high-level `action` ('append_or_insert_demo_clip', 'place_media_asset', 'split_clip', 'trim_clip', 'ripple_delete_clips', 'batch_add_transitions', 'add_captions_or_titles', 'sync_cuts_to_music_beats') OR pass atomic `operations` (rename_project, replace_settings, replace_markers, insert_track, remove_track, replace_track, reorder_tracks, insert_clip, remove_clip, replace_clip, move_clip, replace_track_clips). Before authoring complex new clip/effect/keyframe shapes via `operations`, check read_workspace(detail='editing_reference').",
            edit_project_schema(),
        ),
        definition(
            ToolKind::ControlWorkspaceUi,
            "control_workspace_ui",
            "Operate the live user interface: 'navigate' (open '/projects/<id>', '/match/<demoId>', '/library', '/players', '/delivery', '/tasks', '/settings'), 'set_timeline_view' (seek playheadSeconds, select clipIds, target trackIds, set rangeInSeconds/rangeOutSeconds, toggle playing), 'set_workspace_layout' (switch lens between 'quick' and 'multitrack', or show/hide panels), 'focus_agent_cursor' (highlight the clip/track/time currently discussed).",
            object_schema(
                json!({
                    "action":{"type":"string","enum":["navigate","set_timeline_view","set_workspace_layout","focus_agent_cursor"]},
                    "route":{"type":"string","minLength":1,"maxLength":512},
                    "projectId":uuid_schema(),
                    "demoId":uuid_schema(),
                    "playheadSeconds":{"type":"number","minimum":0},
                    "rangeInSeconds":{"type":["number","null"],"minimum":0},
                    "rangeOutSeconds":{"type":["number","null"],"minimum":0},
                    "playing":{"type":"boolean"},
                    "selectedClipIds":{"type":"array","items":uuid_schema(),"maxItems":128},
                    "targetTrackIds":{"type":"array","items":uuid_schema(),"maxItems":32},
                    "lens":{"type":"string","enum":["quick","multitrack"]},
                    "showPanels":{"type":"array","items":{"type":"string","enum":["project","program","source","tactical","timeline","inspector","agent","mixer"]},"maxItems":8},
                    "hidePanels":{"type":"array","items":{"type":"string","enum":["project","program","source","tactical","timeline","inspector","agent","mixer"]},"maxItems":8},
                    "layoutPreset":{"type":"string","enum":["simple","editing","compare","agent"]},
                    "cursorLabel":{"type":"string","maxLength":160},
                    "cursorTrackId":uuid_schema(),
                    "cursorClipId":uuid_schema(),
                    "cursorTimeSeconds":{"type":"number","minimum":0}
                }),
                &["action"],
            ),
        ),
        definition(
            ToolKind::RequestConfirmation,
            "request_confirmation",
            "Prepare an explicit human-confirmation card for heavy or destructive external execution: 'recording' (requires projectId + baseRevision), 'export' (requires projectId + baseRevision; set recordAndExport=true when unrecorded Demo clips remain and the user wants final MP4 delivery), 'delete_project', 'delete_demo', 'delete_output', 'delete_media_asset', 'launch_cs2_playback' (isolated HLAE CS2 playback), 'stop_cs2_playback', or 'rewrite_demo_cosmetics'. Never executes automatically without human approval.",
            object_schema(
                json!({
                    "action":{"type":"string","enum":["recording","export","delete_project","delete_demo","delete_output","delete_media_asset","launch_cs2_playback","stop_cs2_playback","rewrite_demo_cosmetics"]},
                    "summary":{"type":"string","minLength":1,"maxLength":400},
                    "projectId":uuid_schema(),
                    "baseRevision":{"type":"integer","minimum":1},
                    "clipIds":string_array_schema(64),
                    "encoder":{"type":"string","maxLength":64},
                    "quality":{"type":"integer","minimum":1,"maximum":100},
                    "rangeStartSeconds":{"type":"number","minimum":0},
                    "rangeEndSeconds":{"type":"number","exclusiveMinimum":0},
                    "recordAndExport":{"type":"boolean","default":false},
                    "demoId":uuid_schema(),
                    "assetId":uuid_schema(),
                    "outputKind":{"type":"string","enum":["recording","export"]},
                    "outputId":uuid_schema(),
                    "round":{"type":"integer","minimum":1,"maximum":128},
                    "startTick":{"type":"integer","minimum":0},
                    "playerId":{"type":"string","maxLength":64},
                    "cosmeticPlanId":uuid_schema()
                }),
                &["action", "summary"],
            ),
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

pub(super) fn edit_project_schema() -> Value {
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
            },
            "action":{"type":"string","enum":["append_or_insert_demo_clip","place_media_asset","split_clip","trim_clip","ripple_delete_clips","batch_add_transitions","add_captions_or_titles","sync_cuts_to_music_beats"]},
            "trackId":uuid_schema(),
            "trackKind":{"type":"string","enum":["video","audio","text","caption","overlay"]},
            "trackName":{"type":"string","maxLength":120},
            "insertIndex":{"type":"integer","minimum":0},
            "startSeconds":{"type":"number","minimum":0},
            "durationSeconds":{"type":"number","exclusiveMinimum":0,"maximum":3600},
            "sourceInSeconds":{"type":"number","minimum":0},
            "splitTimeSeconds":{"type":"number","exclusiveMinimum":0},
            "clipId":uuid_schema(),
            "clipIds":{"type":"array","items":uuid_schema(),"maxItems":128},
            "assetId":uuid_schema(),
            "audioAssetId":uuid_schema(),
            "placementMode":{"type":"string","enum":["append","insert","overwrite","fit_to_fill"]},
            "demoClip":{
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "name":{"type":"string","minLength":1,"maxLength":200},
                    "demoId":uuid_schema(),
                    "highlightId":{"type":["string","null"],"maxLength":200},
                    "playerId":{"type":"string","minLength":1,"maxLength":64},
                    "startTick":{"type":"integer","minimum":0},
                    "endTick":{"type":"integer","minimum":1},
                    "preRollSeconds":{"type":"number","minimum":0,"maximum":30},
                    "postRollSeconds":{"type":"number","minimum":0,"maximum":30},
                    "durationSeconds":{"type":"number","exclusiveMinimum":0,"maximum":300},
                    "sourceInSeconds":{"type":"number","minimum":0},
                    "victimPov":{"type":"boolean"},
                    "cameraStyle":{"type":"string","enum":["pov","orbit","dolly","static","tracking","crane","flyby","free"]},
                    "cameraKeys":{"type":"array","maxItems":128,"items":free_camera_key_schema()},
                    "presentation":recording_presentation_schema()
                },
                "required":["name","demoId","playerId","startTick","endTick","durationSeconds"]
            },
            "videoTransitionKind":{"type":"string","enum":["fade","dip","flash","zoom","wipe","slide","blur","glitch","spin"]},
            "audioTransitionKind":{"type":"string","enum":["fade","constant_power"]},
            "transitionSeconds":{"type":"number","minimum":0.05,"maximum":5.0},
            "captions":{
                "type":"array",
                "maxItems":256,
                "items":object_schema(
                    json!({
                        "content":{"type":"string","minLength":1,"maxLength":500},
                        "startSeconds":{"type":"number","minimum":0},
                        "durationSeconds":{"type":"number","exclusiveMinimum":0,"maximum":120},
                        "fontFamily":{"type":"string","maxLength":120},
                        "fontSize":{"type":"number","minimum":12,"maximum":300},
                        "color":{"type":"string","maxLength":32},
                        "background":{"type":["string","null"],"maxLength":32},
                        "align":{"type":"string","enum":["left","center","right"]}
                    }),
                    &["content","startSeconds","durationSeconds"],
                )
            }
        }),
        &["summary"],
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

fn editor_marker_schema() -> Value {
    object_schema(
        json!({
            "id":uuid_schema(),
            "time":{"type":"number","minimum":0},
            "duration":{"type":"number","minimum":0,"default":0},
            "label":{"type":"string","minLength":1,"maxLength":200},
            "color":{"type":"string","minLength":1,"maxLength":64},
            "kind":{"type":"string","enum":["comment","chapter","segmentation"],"default":"comment"},
            "comment":{"type":"string","maxLength":1000,"default":""}
        }),
        &["id", "time", "label", "color"],
    )
}

fn project_edit_operation_schema() -> Value {
    let marker = editor_marker_schema();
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

fn free_camera_key_schema() -> Value {
    object_schema(
        json!({
            "tick":{"type":"integer","minimum":0},
            "x":{"type":"number"},
            "y":{"type":"number"},
            "z":{"type":"number"},
            "yaw":{"type":"number"},
            "pitch":{"type":"number"},
            "roll":{"type":"number","default":0},
            "fov":{"type":"number","minimum":20,"maximum":150,"default":90},
            "interpolation":{"type":"string","enum":["linear","cubic"]}
        }),
        &["tick", "x", "y", "z", "yaw", "pitch", "roll", "fov"],
    )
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
                        "sourceInSeconds":{"type":"number","minimum":0,"default":0,"description":"Offset into recorded Capture (including pre-roll). The used source range is [sourceInSeconds, sourceInSeconds+durationSeconds)."},
                        "victimPov":{"type":"boolean","default":false},
                        "cameraStyle":{"type":"string","enum":["pov","orbit","dolly","static","tracking","crane","flyby","free"]},
                        "cameraKeys":{"type":"array","maxItems":128,"items":free_camera_key_schema()},
                        "presentation":recording_presentation_schema()
                    },
                    "required":["name","demoId","playerId","startTick","endTick","durationSeconds","cameraStyle"]
                }
            }
        }),
        &["summary", "clips"],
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
