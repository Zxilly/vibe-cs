use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{
    CaptureIntent, EditorTransition, EditorTransitionKind, FreeCameraKey, HlaeCameraStyle,
    ProjectChangeAuthor, ProjectEditOperation, ProjectPatch, ProjectPatchScope,
    RecordingPresentation, TextStyle, TimelineClip, TimelineClipMaterial, TimelineClipTransitions,
    TimelinePlacement, TimelineTrack, TrackKind, Transform,
};

use crate::bridge::{DesktopCall, DesktopMethod};

use super::{
    cinematic::canonical_highlight_id,
    story::{
        StoryPresentationInput, apply_agent_patch, reuse_compatible_story_take,
        story_take_candidates,
    },
    tool_host::DesktopAgentToolHost,
};

fn url_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

fn build_query(pairs: &[(&str, Option<String>)]) -> String {
    let mut parts = Vec::new();
    for (key, value) in pairs {
        if let Some(value) = value.as_deref().filter(|text| !text.trim().is_empty()) {
            parts.push(format!("{}={}", url_encode(key), url_encode(value)));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

fn opt_str(input: &Value, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn opt_u64_str(input: &Value, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_u64)
        .map(|v| v.to_string())
}

fn opt_bool_str(input: &Value, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_bool)
        .map(|v| v.to_string())
}

fn req_uuid(input: &Value, key: &str) -> Result<Uuid, String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| format!("{key} must be a valid UUID"))
}

fn opt_uuid(input: &Value, key: &str) -> Result<Option<Uuid>, String> {
    let Some(raw) = input.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    raw.as_str()
        .and_then(|value| Uuid::parse_str(value).ok())
        .map(Some)
        .ok_or_else(|| format!("{key} must be a valid UUID"))
}

/// Fills omitted `duration`, `kind`, and `comment` defaults on `EditorMarker` objects
/// so concise LLM marker calls satisfy `#[serde(deny_unknown_fields)]` domain deserialization.
pub(super) fn normalize_patch_markers_in_place(input: &mut Value) {
    let Some(operations) = input.get_mut("operations").and_then(Value::as_array_mut) else {
        return;
    };
    for operation in operations {
        if operation.get("op").and_then(Value::as_str) == Some("replace_markers")
            && let Some(markers) = operation.get_mut("markers").and_then(Value::as_array_mut)
        {
            for marker in markers {
                normalize_single_marker(marker);
            }
        }
    }
}

fn normalize_single_marker(marker: &mut Value) {
    let Some(obj) = marker.as_object_mut() else {
        return;
    };
    obj.entry("duration".to_owned())
        .or_insert_with(|| json!(0.0));
    obj.entry("kind".to_owned())
        .or_insert_with(|| json!("comment"));
    obj.entry("comment".to_owned()).or_insert_with(|| json!(""));
}

impl DesktopAgentToolHost {
    pub(super) async fn dispatch_call(
        &self,
        method: DesktopMethod,
        path: String,
        body: Option<Value>,
    ) -> Result<Value, String> {
        self.bridge
            .dispatcher
            .dispatch(DesktopCall { method, path, body })
            .await
            .map_err(|error| format!("command {method:?} rejected: {error:?}"))
    }

    pub(super) async fn handle_query_demos_and_library(
        &self,
        input: Value,
    ) -> Result<Value, String> {
        let action = opt_str(&input, "action").ok_or("action is required")?;
        match action.as_str() {
            "list_demos" => {
                let qs = build_query(&[
                    ("search", opt_str(&input, "search")),
                    ("map_name", opt_str(&input, "map")),
                    ("status", opt_str(&input, "status")),
                    ("match_source", opt_str(&input, "matchSource")),
                    ("tag_id", opt_str(&input, "tagId")),
                    ("favorited", opt_bool_str(&input, "favorited")),
                    ("sort", opt_str(&input, "sort")),
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(DesktopMethod::Get, format!("/demos/compact{qs}"), None)
                    .await
            }
            "get_demo" => {
                let id = req_uuid(&input, "demoId")?;
                let demo = self
                    .dispatch_call(DesktopMethod::Get, format!("/demos/{id}"), None)
                    .await?;
                let metadata = self
                    .dispatch_call(DesktopMethod::Get, format!("/demos/{id}/metadata"), None)
                    .await
                    .unwrap_or(Value::Null);
                Ok(json!({ "demo": demo, "metadata": metadata }))
            }
            "list_maps" => {
                self.dispatch_call(DesktopMethod::Get, "/demos/maps".to_owned(), None)
                    .await
            }
            "watch_status" => {
                self.dispatch_call(DesktopMethod::Get, "/demos/watch/status".to_owned(), None)
                    .await
            }
            "rescan_watch_dirs" => {
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/demos/watch/rescan".to_owned(),
                    Some(json!({})),
                )
                .await
            }
            "import_demo_paths" => {
                let paths = input
                    .get("paths")
                    .and_then(Value::as_array)
                    .ok_or("paths array is required for import_demo_paths")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/demos/import".to_owned(),
                    Some(json!({ "paths": paths, "source": "local" })),
                )
                .await
            }
            "scan_directory" => {
                let paths = opt_str(&input, "directory")
                    .map(|dir| vec![dir])
                    .unwrap_or_default();
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/demos/scan".to_owned(),
                    Some(json!({ "paths": paths, "recursive": true })),
                )
                .await
            }
            "update_demo" => {
                let id = req_uuid(&input, "demoId")?;
                let mut body = serde_json::Map::new();
                if let Some(name) = opt_str(&input, "displayName") {
                    body.insert("display_name".to_owned(), json!(name));
                }
                if let Some(notes) = input.get("notes").and_then(Value::as_str) {
                    body.insert("remark".to_owned(), json!(notes));
                }
                if let Some(source) = opt_str(&input, "matchSource") {
                    body.insert("source".to_owned(), json!(source));
                }
                self.dispatch_call(
                    DesktopMethod::Patch,
                    format!("/demos/{id}"),
                    Some(Value::Object(body)),
                )
                .await
            }
            "list_steam_matches" => {
                let qs = build_query(&[
                    ("search", opt_str(&input, "search")),
                    ("steam_id", opt_str(&input, "steamId")),
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(
                    DesktopMethod::Get,
                    format!("/match-history/matches{qs}"),
                    None,
                )
                .await
            }
            "sync_steam_matches" => {
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/match-history/sync".to_owned(),
                    Some(json!({})),
                )
                .await
            }
            "download_steam_match" => {
                let match_id = opt_str(&input, "matchId")
                    .or_else(|| opt_str(&input, "sharecode"))
                    .ok_or("matchId or sharecode is required")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/match-history/download".to_owned(),
                    Some(json!({ "match_id": match_id })),
                )
                .await
            }
            "list_active_downloads" => {
                self.dispatch_call(
                    DesktopMethod::Get,
                    "/match-history/downloads/active".to_owned(),
                    None,
                )
                .await
            }
            "cancel_steam_download" => {
                let job_id = req_uuid(&input, "jobId")?;
                self.dispatch_call(
                    DesktopMethod::Delete,
                    format!("/match-history/download/{job_id}"),
                    None,
                )
                .await
            }
            other => Err(format!(
                "unsupported query_demos_and_library action '{other}'"
            )),
        }
    }

    pub(super) async fn handle_manage_demo_analysis(&self, input: Value) -> Result<Value, String> {
        let action = opt_str(&input, "action").ok_or("action is required")?;
        match action.as_str() {
            "start_analysis" => {
                let demo_id = req_uuid(&input, "demoId")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/demos/{demo_id}/analysis-runs"),
                    Some(json!({})),
                )
                .await
            }
            "analysis_status" | "get_status" => {
                if let Some(run_id) = opt_uuid(&input, "runId")? {
                    self.dispatch_call(DesktopMethod::Get, format!("/analysis-runs/{run_id}"), None)
                        .await
                } else {
                    let demo_id = req_uuid(&input, "demoId")?;
                    self.dispatch_call(
                        DesktopMethod::Get,
                        format!("/demos/{demo_id}/analysis-runs/active"),
                        None,
                    )
                    .await
                }
            }
            "cancel_analysis" => {
                let run_id = req_uuid(&input, "runId")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/analysis-runs/{run_id}/cancel"),
                    Some(json!({})),
                )
                .await
            }
            "generate_tactical_review" => {
                let demo_id = req_uuid(&input, "demoId")?;
                let scope = opt_str(&input, "scope").unwrap_or_else(|| "match".to_owned());
                let tone = opt_str(&input, "tone").unwrap_or_else(|| "coach".to_owned());
                let body = json!({
                    "scope": scope,
                    "tone": tone,
                    "player_id": opt_str(&input, "playerId"),
                    "highlight_ids": input.get("highlightIds").cloned().unwrap_or_else(|| json!([])),
                });
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/demos/{demo_id}/review"),
                    Some(body),
                )
                .await
            }
            other => Err(format!("unsupported manage_demo_analysis action '{other}'")),
        }
    }

    pub(super) async fn handle_query_players_and_lineups(
        &self,
        input: Value,
    ) -> Result<Value, String> {
        let action = opt_str(&input, "action").ok_or("action is required")?;
        match action.as_str() {
            "list_players" => {
                let sort = opt_str(&input, "sort").unwrap_or_else(|| "matches".to_owned());
                let qs = build_query(&[
                    ("search", opt_str(&input, "search")),
                    ("map", opt_str(&input, "map")),
                    ("tag_id", opt_str(&input, "tagId")),
                    ("favorited", opt_bool_str(&input, "favorited")),
                    ("min_matches", opt_u64_str(&input, "minMatches")),
                    ("sort", Some(sort)),
                    ("direction", Some("desc".to_owned())),
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(DesktopMethod::Get, format!("/players{qs}"), None)
                    .await
            }
            "player_profile" => {
                let steam_id = opt_str(&input, "steamId").ok_or("steamId is required")?;
                let encoded = url_encode(&steam_id);
                let profile = self
                    .dispatch_call(DesktopMethod::Get, format!("/players/{encoded}"), None)
                    .await?;
                let metadata = self
                    .dispatch_call(
                        DesktopMethod::Get,
                        format!("/players/{encoded}/metadata"),
                        None,
                    )
                    .await
                    .unwrap_or(Value::Null);
                Ok(json!({ "profile": profile, "metadata": metadata }))
            }
            "player_matches" => {
                let steam_id = opt_str(&input, "steamId").ok_or("steamId is required")?;
                let qs = build_query(&[
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(
                    DesktopMethod::Get,
                    format!("/players/{}/matches{qs}", url_encode(&steam_id)),
                    None,
                )
                .await
            }
            "player_maps" => {
                let steam_id = opt_str(&input, "steamId").ok_or("steamId is required")?;
                let qs = build_query(&[
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(
                    DesktopMethod::Get,
                    format!("/players/{}/maps{qs}", url_encode(&steam_id)),
                    None,
                )
                .await
            }
            "compare_players" => {
                let left = opt_str(&input, "leftSteamId").ok_or("leftSteamId is required")?;
                let right = opt_str(&input, "rightSteamId").ok_or("rightSteamId is required")?;
                let qs = build_query(&[
                    ("left", Some(left)),
                    ("right", Some(right)),
                    ("map", opt_str(&input, "map")),
                ]);
                self.dispatch_call(DesktopMethod::Get, format!("/players/compare{qs}"), None)
                    .await
            }
            "player_heatmap" => {
                let steam_id = opt_str(&input, "steamId").ok_or("steamId is required")?;
                let map = opt_str(&input, "map").ok_or("map is required for player_heatmap")?;
                let qs = build_query(&[("map", Some(map)), ("kind", Some("all".to_owned()))]);
                self.dispatch_call(
                    DesktopMethod::Get,
                    format!("/players/{}/heatmap{qs}", url_encode(&steam_id)),
                    None,
                )
                .await
            }
            "list_lineups" => {
                let qs = build_query(&[
                    ("search", opt_str(&input, "search")),
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(DesktopMethod::Get, format!("/lineups{qs}"), None)
                    .await
            }
            "lineup_maps" => {
                let id = opt_str(&input, "lineupId").ok_or("lineupId is required")?;
                let qs = build_query(&[
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(
                    DesktopMethod::Get,
                    format!("/lineups/{}/maps{qs}", url_encode(&id)),
                    None,
                )
                .await
            }
            other => Err(format!(
                "unsupported query_players_and_lineups action '{other}'"
            )),
        }
    }

    pub(super) async fn handle_manage_review_notes_and_tags(
        &self,
        input: Value,
    ) -> Result<Value, String> {
        let action = opt_str(&input, "action").ok_or("action is required")?;
        match action.as_str() {
            "list_tags" => {
                self.dispatch_call(DesktopMethod::Get, "/review-tags".to_owned(), None)
                    .await
            }
            "create_tag" => {
                let name = opt_str(&input, "name").ok_or("name is required")?;
                let color = opt_str(&input, "color").unwrap_or_else(|| "blue".to_owned());
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/review-tags".to_owned(),
                    Some(json!({ "name": name, "color": color })),
                )
                .await
            }
            "update_tag" => {
                let tag_id = req_uuid(&input, "tagId")?;
                let name = opt_str(&input, "name").ok_or("name is required")?;
                let color = opt_str(&input, "color").unwrap_or_else(|| "blue".to_owned());
                self.dispatch_call(
                    DesktopMethod::Patch,
                    format!("/review-tags/{tag_id}"),
                    Some(json!({ "name": name, "color": color })),
                )
                .await
            }
            "delete_tag" => {
                let tag_id = req_uuid(&input, "tagId")?;
                self.dispatch_call(
                    DesktopMethod::Delete,
                    format!("/review-tags/{tag_id}"),
                    None,
                )
                .await
            }
            "get_metadata" | "set_metadata" => {
                let target = opt_str(&input, "targetKind").ok_or("targetKind is required")?;
                let path = match target.as_str() {
                    "demo" => format!("/demos/{}/metadata", req_uuid(&input, "demoId")?),
                    "round" => {
                        let demo_id = req_uuid(&input, "demoId")?;
                        let round = input
                            .get("round")
                            .and_then(Value::as_u64)
                            .ok_or("round is required")?;
                        format!("/demos/{demo_id}/rounds/{round}/metadata")
                    }
                    "player" => {
                        let steam_id = opt_str(&input, "steamId").ok_or("steamId is required")?;
                        format!("/players/{}/metadata", url_encode(&steam_id))
                    }
                    other => return Err(format!("unsupported targetKind '{other}'")),
                };
                if action == "get_metadata" {
                    return self.dispatch_call(DesktopMethod::Get, path, None).await;
                }
                let current = self
                    .dispatch_call(DesktopMethod::Get, path.clone(), None)
                    .await
                    .unwrap_or_else(|_| json!({}));
                let favorited = input
                    .get("favorited")
                    .and_then(Value::as_bool)
                    .or_else(|| current.get("favorited").and_then(Value::as_bool))
                    .unwrap_or(false);
                let comment = input
                    .get("comment")
                    .and_then(Value::as_str)
                    .or_else(|| current.get("comment").and_then(Value::as_str))
                    .unwrap_or("");
                let tag_ids = input
                    .get("tagIds")
                    .cloned()
                    .or_else(|| current.get("tag_ids").cloned())
                    .unwrap_or_else(|| json!([]));
                self.dispatch_call(
                    DesktopMethod::Put,
                    path,
                    Some(json!({
                        "favorited": favorited,
                        "comment": comment,
                        "tag_ids": tag_ids,
                    })),
                )
                .await
            }
            "batch_demo_metadata" => {
                let demo_ids = input
                    .get("demoIds")
                    .cloned()
                    .ok_or("demoIds array is required")?;
                let body = json!({
                    "demo_ids": demo_ids,
                    "favorited": input.get("favorited").cloned().unwrap_or(Value::Null),
                    "add_tag_ids": input.get("addTagIds").cloned().unwrap_or_else(|| json!([])),
                    "remove_tag_ids": input.get("removeTagIds").cloned().unwrap_or_else(|| json!([])),
                });
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/demos/metadata/batch".to_owned(),
                    Some(body),
                )
                .await
            }
            other => Err(format!(
                "unsupported manage_review_notes_and_tags action '{other}'"
            )),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "single dispatcher handler for project-level management actions"
    )]
    pub(super) async fn handle_manage_projects(&self, input: Value) -> Result<Value, String> {
        let action = opt_str(&input, "action").ok_or("action is required")?;
        match action.as_str() {
            "list_projects" => {
                let projects = self
                    .bridge
                    .storage
                    .list_projects()
                    .await
                    .map_err(|error| format!("unable to list Projects: {error}"))?;
                Ok(json!({
                    "projects": projects.into_iter().map(|project| json!({
                        "id": project.id,
                        "name": project.name,
                        "revision": project.revision,
                        "durationSeconds": project.document.duration_seconds,
                        "trackCount": project.document.tracks.len(),
                        "sourceDemoIds": project.document.settings.source_demo_ids,
                        "updatedAt": project.updated_at,
                    })).collect::<Vec<_>>()
                }))
            }
            "create_project" => {
                let name = opt_str(&input, "name").unwrap_or_else(|| "新作品".to_owned());
                let width =
                    u32::try_from(input.get("width").and_then(Value::as_u64).unwrap_or(1920))
                        .unwrap_or(1920);
                let height =
                    u32::try_from(input.get("height").and_then(Value::as_u64).unwrap_or(1080))
                        .unwrap_or(1080);
                let fps = u32::try_from(input.get("fps").and_then(Value::as_u64).unwrap_or(60))
                    .unwrap_or(60);
                let source_demo_ids: Vec<Uuid> = input
                    .get("sourceDemoIds")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("invalid sourceDemoIds: {e}"))?
                    .unwrap_or_default();
                let now = chrono::Utc::now();
                let story_track_id = Uuid::new_v4();
                let project = vibe_cs_domain::Project {
                    id: Uuid::new_v4(),
                    name,
                    revision: 1,
                    document: vibe_cs_domain::EditingDocument {
                        width,
                        height,
                        fps,
                        duration_seconds: 0.0,
                        story_track_id,
                        tracks: vec![TimelineTrack {
                            id: story_track_id,
                            name: "Story".to_owned(),
                            kind: TrackKind::Video,
                            order: 0,
                            muted: false,
                            solo: false,
                            volume: 1.0,
                            pan: 0.0,
                            keyframes: Vec::new(),
                            locked: false,
                            hidden: false,
                            clips: Vec::new(),
                        }],
                        markers: Vec::new(),
                        settings: vibe_cs_domain::EditingDocumentSettings {
                            source_demo_ids,
                            ripple_sequence_markers: false,
                            use_media_proxies: false,
                        },
                    },
                    created_at: now,
                    updated_at: now,
                };
                let created = self
                    .bridge
                    .storage
                    .create_project(project)
                    .await
                    .map_err(|error| format!("unable to create Project: {error}"))?;
                self.set_active_project(created.id).await;
                serde_json::to_value(created).map_err(|error| error.to_string())
            }
            "get_project" => {
                let project_id = self.resolve_target_project(&input).await?;
                let project = self
                    .bridge
                    .storage
                    .get_project(project_id)
                    .await
                    .map_err(|error| format!("unable to read Project: {error}"))?
                    .ok_or_else(|| "Project does not exist".to_owned())?;
                Ok(json!({ "project": project }))
            }
            "revert_change_group" => {
                let project_id = self.resolve_target_project(&input).await?;
                self.set_active_project(project_id).await;
                let change_group_id = req_uuid(&input, "changeGroupId")?;
                let project = self
                    .bridge
                    .storage
                    .get_project(project_id)
                    .await
                    .map_err(|error| format!("unable to read Project: {error}"))?
                    .ok_or_else(|| "Project does not exist".to_owned())?;
                let expected = input
                    .get("baseRevision")
                    .and_then(Value::as_u64)
                    .unwrap_or(project.revision);
                if expected != project.revision {
                    return Err(format!(
                        "Project revision changed: expected {expected}, current {}",
                        project.revision
                    ));
                }
                let groups = self
                    .bridge
                    .storage
                    .list_project_change_groups(project_id, 128)
                    .await
                    .map_err(|error| format!("unable to read Change Groups: {error}"))?;
                let target = groups
                    .into_iter()
                    .find(|group| group.id == change_group_id)
                    .ok_or_else(|| "Change Group does not exist".to_owned())?;
                let patch = ProjectPatch {
                    project_id,
                    base_revision: project.revision,
                    scope: ProjectPatchScope::Project,
                    author: ProjectChangeAuthor::Agent {
                        session_id: self.session_id,
                        turn_id: self.turn_id,
                    },
                    reverts_change_group_id: Some(change_group_id),
                    summary: format!("撤销修改：{}", target.summary),
                    operations: target.inverse_operations,
                };
                apply_agent_patch(&self.bridge.storage, patch).await
            }
            "create_nested_sequence" => {
                let project_id = self.resolve_target_project(&input).await?;
                let base_revision = self.resolve_revision(project_id, &input).await?;
                let name = opt_str(&input, "name").unwrap_or_else(|| "嵌套序列".to_owned());
                let clip_ids = input
                    .get("clipIds")
                    .cloned()
                    .ok_or("clipIds is required for create_nested_sequence")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/projects/{project_id}/nested-sequences"),
                    Some(json!({
                        "base_revision": base_revision,
                        "name": name,
                        "clip_ids": clip_ids,
                    })),
                )
                .await
            }
            "refresh_nested_sequence" => {
                let project_id = self.resolve_target_project(&input).await?;
                let base_revision = self.resolve_revision(project_id, &input).await?;
                let clip_id = req_uuid(&input, "clipId")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/projects/{project_id}/nested-sequences/{clip_id}/refresh"),
                    Some(json!({ "base_revision": base_revision })),
                )
                .await
            }
            "create_multicam" => {
                let project_id = self.resolve_target_project(&input).await?;
                let base_revision = self.resolve_revision(project_id, &input).await?;
                let asset_ids = input
                    .get("assetIds")
                    .cloned()
                    .ok_or("assetIds is required for create_multicam")?;
                let sync_method =
                    opt_str(&input, "syncMethod").unwrap_or_else(|| "audio".to_owned());
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/projects/{project_id}/multicam"),
                    Some(json!({
                        "base_revision": base_revision,
                        "asset_ids": asset_ids,
                        "sync_method": sync_method,
                        "marker_label": opt_str(&input, "markerLabel"),
                        "switch_audio": input.get("switchAudio").and_then(Value::as_bool).unwrap_or(false),
                    })),
                )
                .await
            }
            "switch_multicam_angle" => {
                let project_id = self.resolve_target_project(&input).await?;
                let base_revision = self.resolve_revision(project_id, &input).await?;
                let group_id = req_uuid(&input, "groupId")?;
                let angle = input
                    .get("angle")
                    .and_then(Value::as_u64)
                    .ok_or("angle is required")?;
                let timeline_time = input
                    .get("timelineTime")
                    .and_then(Value::as_f64)
                    .ok_or("timelineTime is required")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/projects/{project_id}/multicam/switch"),
                    Some(json!({
                        "base_revision": base_revision,
                        "group_id": group_id,
                        "angle": angle,
                        "timeline_time": timeline_time,
                    })),
                )
                .await
            }
            "render_preview" => {
                let project_id = self.resolve_target_project(&input).await?;
                let start = input
                    .get("startSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let end = input
                    .get("endSeconds")
                    .and_then(Value::as_f64)
                    .ok_or("endSeconds is required for render_preview")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/projects/{project_id}/render-previews"),
                    Some(json!({
                        "encoder": "auto",
                        "quality": 75,
                        "range_start_seconds": start,
                        "range_end_seconds": end,
                    })),
                )
                .await
            }
            "clear_render_previews" => {
                let project_id = self.resolve_target_project(&input).await?;
                self.dispatch_call(
                    DesktopMethod::Delete,
                    format!("/projects/{project_id}/render-previews"),
                    None,
                )
                .await
            }
            "list_outputs" => {
                let qs = build_query(&[
                    ("project_id", opt_str(&input, "projectId")),
                    ("kind", opt_str(&input, "kind")),
                    ("search", opt_str(&input, "search")),
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(DesktopMethod::Get, format!("/outputs{qs}"), None)
                    .await
            }
            "list_activities" => {
                let qs = build_query(&[
                    ("project_id", opt_str(&input, "projectId")),
                    ("kind", opt_str(&input, "kind")),
                    ("search", opt_str(&input, "search")),
                    ("page", opt_u64_str(&input, "page")),
                    ("page_size", opt_u64_str(&input, "pageSize")),
                ]);
                self.dispatch_call(DesktopMethod::Get, format!("/activities{qs}"), None)
                    .await
            }
            "check_environment" => {
                let quick = self
                    .dispatch_call(DesktopMethod::Get, "/config/quick-check".to_owned(), None)
                    .await
                    .unwrap_or(Value::Null);
                let hlae = self
                    .dispatch_call(DesktopMethod::Get, "/hlae/status".to_owned(), None)
                    .await
                    .unwrap_or(Value::Null);
                let storage = self
                    .dispatch_call(DesktopMethod::Get, "/storage/status".to_owned(), None)
                    .await
                    .unwrap_or(Value::Null);
                Ok(json!({
                    "quickCheck": quick,
                    "hlaeStatus": hlae,
                    "storageStatus": storage,
                }))
            }
            other => Err(format!("unsupported manage_projects action '{other}'")),
        }
    }

    pub(super) async fn handle_manage_media_and_audio(
        &self,
        input: Value,
    ) -> Result<Value, String> {
        let action = opt_str(&input, "action").ok_or("action is required")?;
        match action.as_str() {
            "import_local_media" => {
                let path = opt_str(&input, "path").ok_or("path is required")?;
                let project_id =
                    opt_uuid(&input, "projectId")?.or(*self.active_project_id.lock().await);
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/media/assets/import".to_owned(),
                    Some(json!({
                        "path": path,
                        "project_id": project_id,
                        "name": Value::Null,
                        "kind": Value::Null,
                    })),
                )
                .await
            }
            "analyze_music_beats" => {
                let asset_id = req_uuid(&input, "assetId")?;
                let qs = build_query(&[
                    (
                        "start_seconds",
                        input
                            .get("startSeconds")
                            .and_then(Value::as_f64)
                            .map(|v| v.to_string()),
                    ),
                    (
                        "end_seconds",
                        input
                            .get("endSeconds")
                            .and_then(Value::as_f64)
                            .map(|v| v.to_string()),
                    ),
                ]);
                let analysis = self
                    .dispatch_call(
                        DesktopMethod::Get,
                        format!("/media/assets/{asset_id}/audio-analysis{qs}"),
                        None,
                    )
                    .await?;
                Ok(compact_audio_analysis(&analysis))
            }
            "preview_beat_alignment" => {
                let asset_id = req_uuid(&input, "assetId")?;
                let analysis = self
                    .dispatch_call(
                        DesktopMethod::Get,
                        format!("/media/assets/{asset_id}/audio-analysis"),
                        None,
                    )
                    .await?;
                let beats = analysis.get("beats").cloned().unwrap_or_else(|| json!([]));
                let durations = input
                    .get("clipDurations")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let clips = durations
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, val)| {
                        val.as_f64().map(|dur| {
                            json!({
                                "clip_id": format!("clip-{idx}"),
                                "source_duration_seconds": dur,
                            })
                        })
                    })
                    .collect::<Vec<_>>();
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/media/audio/align-clips".to_owned(),
                    Some(json!({
                        "beats": beats,
                        "clips": clips,
                        "options": {
                            "timeline_start_seconds": input.get("startSeconds").and_then(Value::as_f64).unwrap_or(0.0),
                            "maximum_duration_change_ratio": 0.35,
                            "beats_per_phrase": 4,
                            "prefer_strong_boundaries": true,
                        }
                    })),
                )
                .await
            }
            "extract_audio" => {
                let asset_id = req_uuid(&input, "assetId")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/media/assets/{asset_id}/extract-audio"),
                    Some(json!({})),
                )
                .await
            }
            "set_asset_markers" => {
                let asset_id = req_uuid(&input, "assetId")?;
                let mut markers = input
                    .get("markers")
                    .cloned()
                    .ok_or("markers array is required")?;
                if let Some(arr) = markers.as_array_mut() {
                    for marker in arr {
                        normalize_single_marker(marker);
                    }
                }
                self.dispatch_call(
                    DesktopMethod::Put,
                    format!("/media/assets/{asset_id}/markers"),
                    Some(json!({ "markers": markers })),
                )
                .await
            }
            "generate_proxy" => {
                let asset_id = req_uuid(&input, "assetId")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/media/assets/{asset_id}/proxy"),
                    Some(json!({})),
                )
                .await
            }
            "cleanup_proxies" => {
                self.dispatch_call(
                    DesktopMethod::Post,
                    "/media/proxies/cleanup".to_owned(),
                    Some(json!({})),
                )
                .await
            }
            "relink_media" => {
                let asset_id = req_uuid(&input, "assetId")?;
                let path = opt_str(&input, "path").ok_or("path is required")?;
                self.dispatch_call(
                    DesktopMethod::Post,
                    format!("/media/assets/{asset_id}/relink"),
                    Some(json!({ "path": path })),
                )
                .await
            }
            other => Err(format!(
                "unsupported manage_media_and_audio action '{other}'"
            )),
        }
    }

    pub(super) async fn handle_manage_cosmetics(&self, input: Value) -> Result<Value, String> {
        let action = opt_str(&input, "action").ok_or("action is required")?;
        match action.as_str() {
            "search_cosmetics" | "search_catalog" => {
                let catalog = self
                    .dispatch_call(DesktopMethod::Get, "/cosmetics/catalog".to_owned(), None)
                    .await?;
                let search = opt_str(&input, "search").map(|s| s.to_lowercase());
                let items = catalog
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|item| {
                        search.as_ref().is_none_or(|query| {
                            serde_json::to_string(item)
                                .unwrap_or_default()
                                .to_lowercase()
                                .contains(query)
                        })
                    })
                    .take(40)
                    .cloned()
                    .collect::<Vec<_>>();
                Ok(json!({ "items": items, "truncated": items.len() == 40 }))
            }
            "inspect_demo_cosmetics" => {
                let demo_id = req_uuid(&input, "demoId")?;
                self.dispatch_call(
                    DesktopMethod::Get,
                    format!("/demos/{demo_id}/cosmetics"),
                    None,
                )
                .await
            }
            "list_cosmetic_plans" | "list_plans" => {
                let demo_id = req_uuid(&input, "demoId")?;
                self.dispatch_call(
                    DesktopMethod::Get,
                    format!("/demos/{demo_id}/cosmetics/plans"),
                    None,
                )
                .await
            }
            "save_cosmetic_plan" | "save_plan" => {
                let demo_id = req_uuid(&input, "demoId")?;
                let name = opt_str(&input, "name").unwrap_or_else(|| "皮肤覆写计划".to_owned());
                let patches = input.get("patches").cloned().unwrap_or_else(|| json!([]));
                if let Some(plan_id) = opt_uuid(&input, "planId")? {
                    self.dispatch_call(
                        DesktopMethod::Put,
                        format!("/demos/{demo_id}/cosmetics/plans/{plan_id}"),
                        Some(json!({ "name": name, "patches": patches })),
                    )
                    .await
                } else {
                    self.dispatch_call(
                        DesktopMethod::Post,
                        format!("/demos/{demo_id}/cosmetics/plans"),
                        Some(json!({ "name": name, "patches": patches })),
                    )
                    .await
                }
            }
            "delete_cosmetic_plan" | "delete_plan" => {
                let demo_id = req_uuid(&input, "demoId")?;
                let plan_id = req_uuid(&input, "planId")?;
                self.dispatch_call(
                    DesktopMethod::Delete,
                    format!("/demos/{demo_id}/cosmetics/plans/{plan_id}"),
                    None,
                )
                .await
            }
            other => Err(format!("unsupported manage_cosmetics action '{other}'")),
        }
    }

    pub(super) fn handle_control_workspace_ui(&self, input: &Value) -> Result<Value, String> {
        let action = opt_str(input, "action").ok_or("action is required")?;
        if action == "navigate" {
            let route = opt_str(input, "route").ok_or("route is required for navigate")?;
            if !route.starts_with('/') {
                return Err("navigate route must start with '/'".to_owned());
            }
        }
        Ok(json!({
            "status": "ui_command_emitted",
            "uiCommand": input,
        }))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "cohesive surgical timeline edit dispatcher over the single canonical EditingDocument"
    )]
    pub(super) async fn handle_edit_timeline_convenience(
        &self,
        input: Value,
    ) -> Result<Value, String> {
        let project_id = self.resolve_target_project(&input).await?;
        self.set_active_project(project_id).await;
        let project = self
            .bridge
            .storage
            .get_project(project_id)
            .await
            .map_err(|error| format!("unable to read Project: {error}"))?
            .ok_or_else(|| "Project does not exist".to_owned())?;
        if let Some(expected) = input.get("baseRevision").and_then(Value::as_u64)
            && expected != project.revision
        {
            return Err(format!(
                "Project revision changed: expected {expected}, current {}",
                project.revision
            ));
        }
        let action = opt_str(&input, "action").ok_or("action is required")?;
        let summary = opt_str(&input, "summary").unwrap_or_else(|| "更新作品时间线".to_owned());
        let story_id = project.document.story_track_id;

        let operations: Vec<ProjectEditOperation> = match action.as_str() {
            "append_or_insert_demo_clip" => {
                let spec = input
                    .get("demoClip")
                    .ok_or("demoClip object is required for append_or_insert_demo_clip")?;
                let demo_id = req_uuid(spec, "demoId")?;
                let name = opt_str(spec, "name").ok_or("demoClip.name is required")?;
                let player_id = opt_str(spec, "playerId").ok_or("demoClip.playerId is required")?;
                let start_tick = spec
                    .get("startTick")
                    .and_then(Value::as_u64)
                    .ok_or("demoClip.startTick is required")?;
                let end_tick = spec
                    .get("endTick")
                    .and_then(Value::as_u64)
                    .ok_or("demoClip.endTick is required")?;
                let duration = spec
                    .get("durationSeconds")
                    .and_then(Value::as_f64)
                    .ok_or("demoClip.durationSeconds is required")?;
                let source_in = spec
                    .get("sourceInSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let pre_roll = spec
                    .get("preRollSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.5);
                let post_roll = spec
                    .get("postRollSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0);
                let victim_pov = spec
                    .get("victimPov")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let camera_style: HlaeCameraStyle = spec
                    .get("cameraStyle")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("invalid cameraStyle: {e}"))?
                    .unwrap_or(HlaeCameraStyle::Pov);
                let camera_keys: Vec<FreeCameraKey> = spec
                    .get("cameraKeys")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("invalid cameraKeys: {e}"))?
                    .unwrap_or_default();
                let presentation: Option<RecordingPresentation> = spec
                    .get("presentation")
                    .cloned()
                    .map(serde_json::from_value::<StoryPresentationInput>)
                    .transpose()
                    .map_err(|e| format!("invalid presentation: {e}"))?
                    .map(Into::into);
                let highlight_id =
                    opt_str(spec, "highlightId").map(|id| canonical_highlight_id(demo_id, &id));

                let target_track_id = opt_uuid(&input, "trackId")?.unwrap_or(story_id);
                let track = project
                    .document
                    .tracks
                    .iter()
                    .find(|track| track.id == target_track_id)
                    .ok_or("target track not found")?;

                let new_clip = TimelineClip {
                    id: Uuid::new_v4(),
                    name,
                    capture_intent: Some(CaptureIntent {
                        demo_id,
                        highlight_id,
                        player_id,
                        start_tick,
                        end_tick,
                        pre_roll_seconds: pre_roll,
                        post_roll_seconds: post_roll,
                        victim_pov,
                        camera_style,
                        camera_keys,
                        presentation,
                    }),
                    material: TimelineClipMaterial::Planned,
                    placement: TimelinePlacement {
                        start: 0.0,
                        duration,
                        source_in,
                        source_out: source_in + duration,
                        speed: 1.0,
                        reverse: false,
                        frame_hold_source_time: None,
                        volume: 1.0,
                        pan: 0.0,
                        enabled: true,
                    },
                    transform: Transform::default(),
                    effects: Vec::new(),
                    transitions: TimelineClipTransitions::default(),
                    text: None,
                    metadata: json!({}),
                    group_id: None,
                    link_group_id: None,
                    keyframes: Vec::new(),
                    speed_segments: Vec::new(),
                };
                let recording_defaults = self
                    .bridge
                    .storage
                    .get_config()
                    .await
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default()
                    .recording;
                let mut takes = story_take_candidates(&project);
                let new_clip =
                    reuse_compatible_story_take(new_clip, &mut takes, &recording_defaults)
                        .unwrap_or_else(|_| TimelineClip {
                            id: Uuid::new_v4(),
                            ..track
                                .clips
                                .first()
                                .cloned()
                                .unwrap_or_else(|| unreachable!())
                        });

                let mut ops = Vec::new();
                if !project.document.settings.source_demo_ids.contains(&demo_id)
                    && project.document.settings.source_demo_ids.len()
                        < vibe_cs_domain::MAX_PROJECT_SOURCE_DEMOS
                {
                    let mut settings = project.document.settings.clone();
                    settings.source_demo_ids.push(demo_id);
                    ops.push(ProjectEditOperation::ReplaceSettings { settings });
                }

                let mut clips = track.clips.clone();
                let index = input
                    .get("insertIndex")
                    .and_then(Value::as_u64)
                    .and_then(|i| usize::try_from(i).ok())
                    .map_or(clips.len(), |i| i.min(clips.len()));
                let mut inserted = new_clip;
                if target_track_id == story_id {
                    clips.insert(index, inserted);
                    reflow_story_clips(&mut clips);
                    ops.push(ProjectEditOperation::ReplaceTrackClips {
                        track_id: story_id,
                        clips,
                    });
                } else {
                    inserted.placement.start = input
                        .get("startSeconds")
                        .and_then(Value::as_f64)
                        .unwrap_or_else(|| {
                            clips
                                .last()
                                .map_or(0.0, |c| c.placement.start + c.placement.duration)
                        });
                    ops.push(ProjectEditOperation::InsertClip {
                        track_id: target_track_id,
                        index,
                        clip: Box::new(inserted),
                    });
                }
                ops
            }
            "place_media_asset" => {
                let asset_id = req_uuid(&input, "assetId")?;
                let asset = self
                    .bridge
                    .storage
                    .get_asset(asset_id)
                    .await
                    .map_err(|e| format!("unable to read MediaAsset: {e}"))?
                    .ok_or("MediaAsset does not exist")?;
                let media_duration = asset
                    .duration_seconds
                    .unwrap_or(5.0)
                    .max(1.0 / f64::from(project.document.fps));
                let start = input
                    .get("startSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let source_in = input
                    .get("sourceInSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let max_usable = (media_duration - source_in).max(0.1);
                let requested_dur = input
                    .get("durationSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or_else(|| {
                        if asset.kind.eq_ignore_ascii_case("audio")
                            && project.document.duration_seconds > 0.5
                        {
                            project.document.duration_seconds.min(max_usable)
                        } else {
                            max_usable
                        }
                    });
                let mode = opt_str(&input, "placementMode").unwrap_or_else(|| "insert".to_owned());
                let (duration, speed, source_out) = if mode == "fit_to_fill" && requested_dur > 0.0
                {
                    let spd = (max_usable / requested_dur).clamp(0.0625, 16.0);
                    (requested_dur, spd, source_in + requested_dur * spd)
                } else {
                    let dur = requested_dur.min(max_usable);
                    (dur, 1.0, source_in + dur)
                };
                let desired_kind = match opt_str(&input, "trackKind").as_deref() {
                    Some("audio") => TrackKind::Audio,
                    Some("overlay") => TrackKind::Overlay,
                    Some("video") => TrackKind::Video,
                    _ if asset.kind.eq_ignore_ascii_case("audio") => TrackKind::Audio,
                    _ if asset.kind.eq_ignore_ascii_case("image") => TrackKind::Overlay,
                    _ => TrackKind::Video,
                };
                let clip = TimelineClip {
                    id: Uuid::new_v4(),
                    name: asset.name.clone(),
                    capture_intent: None,
                    material: TimelineClipMaterial::Asset {
                        asset_id: asset.id,
                        media_duration_seconds: media_duration,
                    },
                    placement: TimelinePlacement {
                        start,
                        duration,
                        source_in,
                        source_out,
                        speed,
                        reverse: false,
                        frame_hold_source_time: None,
                        volume: if matches!(desired_kind, TrackKind::Audio) {
                            0.7
                        } else {
                            1.0
                        },
                        pan: 0.0,
                        enabled: true,
                    },
                    transform: Transform::default(),
                    effects: Vec::new(),
                    transitions: TimelineClipTransitions::default(),
                    text: None,
                    metadata: json!({}),
                    group_id: None,
                    link_group_id: None,
                    keyframes: Vec::new(),
                    speed_segments: Vec::new(),
                };

                let existing_track = opt_uuid(&input, "trackId")?
                    .and_then(|id| project.document.tracks.iter().find(|t| t.id == id))
                    .or_else(|| {
                        project.document.tracks.iter().find(|t| {
                            t.kind == desired_kind
                                && (desired_kind == TrackKind::Video || t.id != story_id)
                        })
                    });

                if let Some(track) = existing_track {
                    if track.id == story_id {
                        let mut clips = track.clips.clone();
                        clips.push(clip);
                        reflow_story_clips(&mut clips);
                        vec![ProjectEditOperation::ReplaceTrackClips {
                            track_id: story_id,
                            clips,
                        }]
                    } else {
                        vec![ProjectEditOperation::InsertClip {
                            track_id: track.id,
                            index: track.clips.len(),
                            clip: Box::new(clip),
                        }]
                    }
                } else {
                    let new_track = TimelineTrack {
                        id: Uuid::new_v4(),
                        name: opt_str(&input, "trackName").unwrap_or_else(|| match desired_kind {
                            TrackKind::Audio => "Music".to_owned(),
                            TrackKind::Overlay => "Overlay".to_owned(),
                            _ => "Track".to_owned(),
                        }),
                        kind: desired_kind,
                        order: u32::try_from(project.document.tracks.len()).unwrap_or(0),
                        muted: false,
                        solo: false,
                        volume: 1.0,
                        pan: 0.0,
                        keyframes: Vec::new(),
                        locked: false,
                        hidden: false,
                        clips: vec![clip],
                    };
                    vec![ProjectEditOperation::InsertTrack {
                        index: project.document.tracks.len(),
                        track: Box::new(new_track),
                    }]
                }
            }
            "split_clip" => {
                let clip_id = req_uuid(&input, "clipId")?;
                let split_time = input
                    .get("splitTimeSeconds")
                    .and_then(Value::as_f64)
                    .ok_or("splitTimeSeconds is required for split_clip")?;
                let track = project
                    .document
                    .tracks
                    .iter()
                    .find(|t| t.clips.iter().any(|c| c.id == clip_id))
                    .ok_or("clipId not found on any track")?;
                let idx = track
                    .clips
                    .iter()
                    .position(|c| c.id == clip_id)
                    .expect("clip index");
                let target = &track.clips[idx];
                let local = split_time - target.placement.start;
                let min_frame = 1.0 / f64::from(project.document.fps);
                if local <= min_frame || local >= target.placement.duration - min_frame {
                    return Err(
                        "splitTimeSeconds must lie strictly inside the clip bounds".to_owned()
                    );
                }
                let mut left = target.clone();
                let mut right = target.clone();
                right.id = Uuid::new_v4();
                left.placement.duration = local;
                left.placement.source_out = left.placement.source_in + local * left.placement.speed;
                left.transitions.video_out = None;
                left.transitions.audio_out = None;
                right.placement.start = split_time;
                right.placement.duration = target.placement.duration - local;
                right.placement.source_in = left.placement.source_out;
                right.transitions.video_in = None;
                right.transitions.audio_in = None;
                let mut clips = track.clips.clone();
                clips[idx] = left;
                clips.insert(idx + 1, right);
                if track.id == story_id {
                    reflow_story_clips(&mut clips);
                }
                vec![ProjectEditOperation::ReplaceTrackClips {
                    track_id: track.id,
                    clips,
                }]
            }
            "trim_clip" => {
                let clip_id = req_uuid(&input, "clipId")?;
                let track = project
                    .document
                    .tracks
                    .iter()
                    .find(|t| t.clips.iter().any(|c| c.id == clip_id))
                    .ok_or("clipId not found on any track")?;
                let mut clips = track.clips.clone();
                let clip = clips
                    .iter_mut()
                    .find(|c| c.id == clip_id)
                    .expect("target clip");
                if let Some(source_in) = input.get("sourceInSeconds").and_then(Value::as_f64) {
                    clip.placement.source_in = source_in;
                }
                if let Some(duration) = input.get("durationSeconds").and_then(Value::as_f64) {
                    clip.placement.duration = duration;
                }
                if let Some(start) = input.get("startSeconds").and_then(Value::as_f64)
                    && track.id != story_id
                {
                    clip.placement.start = start;
                }
                if clip.speed_segments.is_empty() {
                    clip.placement.source_out =
                        clip.placement.source_in + clip.placement.duration * clip.placement.speed;
                }
                if track.id == story_id {
                    reflow_story_clips(&mut clips);
                }
                vec![ProjectEditOperation::ReplaceTrackClips {
                    track_id: track.id,
                    clips,
                }]
            }
            "ripple_delete_clips" => {
                let mut ids = Vec::new();
                if let Some(single) = opt_uuid(&input, "clipId")? {
                    ids.push(single);
                }
                if let Some(arr) = input.get("clipIds").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(id) = item.as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                            ids.push(id);
                        }
                    }
                }
                if ids.is_empty() {
                    return Err("clipId or clipIds required for ripple_delete_clips".to_owned());
                }
                let mut ops = Vec::new();
                for track in &project.document.tracks {
                    if track.clips.iter().any(|c| ids.contains(&c.id)) {
                        let mut clips = track
                            .clips
                            .iter()
                            .filter(|c| !ids.contains(&c.id))
                            .cloned()
                            .collect::<Vec<_>>();
                        if track.id == story_id {
                            reflow_story_clips(&mut clips);
                        }
                        ops.push(ProjectEditOperation::ReplaceTrackClips {
                            track_id: track.id,
                            clips,
                        });
                    }
                }
                if ops.is_empty() {
                    return Err("no matching clips found to delete".to_owned());
                }
                ops
            }
            "batch_add_transitions" => {
                let duration_seconds = input
                    .get("transitionSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.25)
                    .clamp(0.05, 5.0);
                let video_kind: Option<EditorTransitionKind> = input
                    .get("videoTransitionKind")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("invalid videoTransitionKind: {e}"))?
                    .or(Some(EditorTransitionKind::Fade));
                let audio_kind: Option<EditorTransitionKind> = input
                    .get("audioTransitionKind")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("invalid audioTransitionKind: {e}"))?;
                let filter_ids: Option<Vec<Uuid>> = input
                    .get("clipIds")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                            .collect()
                    })
                    .filter(|v: &Vec<Uuid>| !v.is_empty());

                let target_track_id = opt_uuid(&input, "trackId")?.unwrap_or(story_id);
                let track = project
                    .document
                    .tracks
                    .iter()
                    .find(|t| t.id == target_track_id)
                    .ok_or("target track not found")?;
                let mut clips = track.clips.clone();
                for clip in &mut clips {
                    if filter_ids
                        .as_ref()
                        .is_some_and(|ids| !ids.contains(&clip.id))
                    {
                        continue;
                    }
                    let safe_dur = duration_seconds.min((clip.placement.duration * 0.4).max(0.05));
                    if clip.placement.duration <= safe_dur * 2.05 {
                        continue;
                    }
                    if let Some(vk) = video_kind {
                        let tr = EditorTransition {
                            kind: vk,
                            duration_seconds: safe_dur,
                        };
                        clip.transitions.video_in = Some(tr.clone());
                        clip.transitions.video_out = Some(tr);
                    }
                    if let Some(ak) = audio_kind {
                        let tr = EditorTransition {
                            kind: ak,
                            duration_seconds: safe_dur,
                        };
                        clip.transitions.audio_in = Some(tr.clone());
                        clip.transitions.audio_out = Some(tr);
                    }
                }
                vec![ProjectEditOperation::ReplaceTrackClips {
                    track_id: track.id,
                    clips,
                }]
            }
            "add_captions_or_titles" => {
                let items = input
                    .get("captions")
                    .and_then(Value::as_array)
                    .ok_or("captions array is required for add_captions_or_titles")?;
                if items.is_empty() {
                    return Err("captions array must not be empty".to_owned());
                }
                let kind = match opt_str(&input, "trackKind").as_deref() {
                    Some("text") => TrackKind::Text,
                    _ => TrackKind::Caption,
                };
                let new_clips = items
                    .iter()
                    .map(|item| {
                        let content =
                            opt_str(item, "content").ok_or("caption content is required")?;
                        let start = item
                            .get("startSeconds")
                            .and_then(Value::as_f64)
                            .ok_or("caption startSeconds is required")?;
                        let duration = item
                            .get("durationSeconds")
                            .and_then(Value::as_f64)
                            .ok_or("caption durationSeconds is required")?;
                        Ok(TimelineClip {
                            id: Uuid::new_v4(),
                            name: content.chars().take(32).collect(),
                            capture_intent: None,
                            material: TimelineClipMaterial::Planned,
                            placement: TimelinePlacement {
                                start,
                                duration,
                                source_in: 0.0,
                                source_out: duration,
                                speed: 1.0,
                                reverse: false,
                                frame_hold_source_time: None,
                                volume: 1.0,
                                pan: 0.0,
                                enabled: true,
                            },
                            transform: Transform::default(),
                            effects: Vec::new(),
                            transitions: TimelineClipTransitions::default(),
                            text: Some(TextStyle {
                                content,
                                font_family: opt_str(item, "fontFamily")
                                    .unwrap_or_else(|| "Arial".to_owned()),
                                font_asset_id: None,
                                font_size: item.get("fontSize").and_then(Value::as_f64).unwrap_or(
                                    if kind == TrackKind::Caption {
                                        48.0
                                    } else {
                                        72.0
                                    },
                                ),
                                color: opt_str(item, "color")
                                    .unwrap_or_else(|| "#FFFFFF".to_owned()),
                                background: item
                                    .get("background")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned),
                                align: opt_str(item, "align")
                                    .unwrap_or_else(|| "center".to_owned()),
                            }),
                            metadata: json!({}),
                            group_id: None,
                            link_group_id: None,
                            keyframes: Vec::new(),
                            speed_segments: Vec::new(),
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;

                let existing = opt_uuid(&input, "trackId")?
                    .and_then(|id| project.document.tracks.iter().find(|t| t.id == id))
                    .or_else(|| project.document.tracks.iter().find(|t| t.kind == kind));
                if let Some(track) = existing {
                    let mut clips = track.clips.clone();
                    clips.extend(new_clips);
                    clips.sort_by(|a, b| a.placement.start.total_cmp(&b.placement.start));
                    vec![ProjectEditOperation::ReplaceTrackClips {
                        track_id: track.id,
                        clips,
                    }]
                } else {
                    let track = TimelineTrack {
                        id: Uuid::new_v4(),
                        name: opt_str(&input, "trackName").unwrap_or_else(|| {
                            if kind == TrackKind::Caption {
                                "Captions".to_owned()
                            } else {
                                "Titles".to_owned()
                            }
                        }),
                        kind,
                        order: u32::try_from(project.document.tracks.len()).unwrap_or(0),
                        muted: false,
                        solo: false,
                        volume: 1.0,
                        pan: 0.0,
                        keyframes: Vec::new(),
                        locked: false,
                        hidden: false,
                        clips: new_clips,
                    };
                    vec![ProjectEditOperation::InsertTrack {
                        index: project.document.tracks.len(),
                        track: Box::new(track),
                    }]
                }
            }
            "sync_cuts_to_music_beats" => {
                let audio_asset_id = opt_uuid(&input, "audioAssetId")?
                    .or(opt_uuid(&input, "assetId")?)
                    .ok_or("audioAssetId is required for sync_cuts_to_music_beats")?;
                let analysis = self
                    .dispatch_call(
                        DesktopMethod::Get,
                        format!("/media/assets/{audio_asset_id}/audio-analysis"),
                        None,
                    )
                    .await?;
                let beats = analysis.get("beats").cloned().unwrap_or_else(|| json!([]));
                let story = project
                    .document
                    .tracks
                    .iter()
                    .find(|t| t.id == story_id)
                    .ok_or("Story track not found")?;
                if story.clips.is_empty() {
                    return Err("Story track has no clips to align to beats".to_owned());
                }
                let beat_clips = story
                    .clips
                    .iter()
                    .map(|clip| {
                        let max_cov = match &clip.material {
                            TimelineClipMaterial::Asset {
                                media_duration_seconds,
                                ..
                            }
                            | TimelineClipMaterial::Take {
                                media_duration_seconds,
                                ..
                            }
                            | TimelineClipMaterial::Sequence {
                                media_duration_seconds,
                                ..
                            } => Some((media_duration_seconds - clip.placement.source_in).max(0.5)),
                            TimelineClipMaterial::Planned => None,
                        };
                        let mut item = json!({
                            "clip_id": clip.id.to_string(),
                            "source_duration_seconds": clip.placement.duration,
                            "minimum_duration_seconds": 0.6,
                        });
                        if let Some(max_dur) = max_cov {
                            item["maximum_duration_seconds"] = json!(max_dur);
                        }
                        item
                    })
                    .collect::<Vec<_>>();
                let draft = self
                    .dispatch_call(
                        DesktopMethod::Post,
                        "/media/audio/align-clips".to_owned(),
                        Some(json!({
                            "beats": beats,
                            "clips": beat_clips,
                            "options": {
                                "timeline_start_seconds": 0.0,
                                "maximum_duration_change_ratio": 0.4,
                                "beats_per_phrase": 4,
                                "prefer_strong_boundaries": true,
                            }
                        })),
                    )
                    .await?;
                let placements = draft
                    .get("placements")
                    .or_else(|| draft.get("clips"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut clips = story.clips.clone();
                for (idx, clip) in clips.iter_mut().enumerate() {
                    if let Some(aligned) = placements
                        .iter()
                        .find(|p| {
                            p.get("clip_id").and_then(Value::as_str)
                                == Some(clip.id.to_string().as_str())
                        })
                        .or_else(|| placements.get(idx))
                        && let Some(new_dur) = aligned
                            .get("duration_seconds")
                            .or_else(|| aligned.get("duration"))
                            .and_then(Value::as_f64)
                            .filter(|d| *d > 0.2)
                    {
                        clip.placement.duration = new_dur;
                        if clip.speed_segments.is_empty() {
                            clip.placement.source_out =
                                clip.placement.source_in + new_dur * clip.placement.speed;
                        }
                    }
                }
                reflow_story_clips(&mut clips);
                vec![ProjectEditOperation::ReplaceTrackClips {
                    track_id: story_id,
                    clips,
                }]
            }
            other => {
                return Err(format!(
                    "unsupported edit_timeline_convenience action '{other}'"
                ));
            }
        };

        let patch = ProjectPatch {
            project_id,
            base_revision: project.revision,
            scope: ProjectPatchScope::Project,
            author: ProjectChangeAuthor::Agent {
                session_id: self.session_id,
                turn_id: self.turn_id,
            },
            reverts_change_group_id: None,
            summary,
            operations,
        };
        apply_agent_patch(&self.bridge.storage, patch).await
    }
}

fn reflow_story_clips(clips: &mut [TimelineClip]) {
    let mut cursor = 0.0;
    for clip in clips {
        clip.placement.start = cursor;
        cursor += clip.placement.duration;
    }
}

fn compact_audio_analysis(analysis: &Value) -> Value {
    let beats = analysis
        .get("beats")
        .and_then(Value::as_array)
        .map(|items| items.iter().take(128).cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let total_beats = analysis
        .get("beats")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    json!({
        "durationSeconds": analysis.get("duration_seconds"),
        "bpm": analysis.get("bpm"),
        "tempoConfidence": analysis.get("tempo_confidence"),
        "sections": analysis.get("sections"),
        "rhythmDiagnostics": analysis.get("rhythm_diagnostics"),
        "limitations": analysis.get("limitations"),
        "totalBeatCount": total_beats,
        "beatsSample": beats,
        "beatsTruncated": total_beats > 128,
    })
}
