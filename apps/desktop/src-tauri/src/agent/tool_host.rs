use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_agent::AgentToolHost;
use vibe_cs_application::ProjectDelivery;
use vibe_cs_domain::{
    HlaeCameraStyle, ProjectChangeAuthor, ProjectEditOperation, ProjectPatch, ProjectPatchScope,
};

use crate::{
    agent_context::{
        app_overview_context, timeline_event_coverage, workspace_assets, workspace_context,
        workspace_event_coverage,
    },
    bridge::DesktopMethod,
};

use super::{
    cinematic::CinematicReplayHost,
    evidence::{load_demos_evidence, project_demo_ids},
    story::{
        AgentProjectPatchInput, ReplaceStoryTimelineInput, StoryClipInput, apply_agent_patch,
        reuse_compatible_story_take, story_take_candidates,
    },
    tool_domains::normalize_patch_markers_in_place,
    types::AgentBridge,
};

#[derive(Debug)]
pub(super) struct DesktopAgentToolHost {
    pub(super) cinematic: Vec<CinematicReplayHost>,
    pub(super) evidence: Value,
    pub(super) workspace: Value,
    pub(super) bridge: AgentBridge,
    pub(super) active_project_id: Mutex<Option<Uuid>>,
    pub(super) session_id: Uuid,
    pub(super) turn_id: Uuid,
}

impl DesktopAgentToolHost {
    pub(super) async fn resolve_target_project(&self, input: &Value) -> Result<Uuid, String> {
        if let Some(explicit) = input
            .get("projectId")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
        {
            return Ok(explicit);
        }
        (*self.active_project_id.lock().await).ok_or_else(|| {
            "No active Project is selected; pass projectId or call manage_projects(action='create_project') first".to_owned()
        })
    }

    pub(super) async fn resolve_revision(
        &self,
        project_id: Uuid,
        input: &Value,
    ) -> Result<u64, String> {
        if let Some(rev) = input.get("baseRevision").and_then(Value::as_u64) {
            return Ok(rev);
        }
        let project = self
            .bridge
            .storage
            .get_project(project_id)
            .await
            .map_err(|error| format!("unable to read Project: {error}"))?
            .ok_or_else(|| "Project does not exist".to_owned())?;
        Ok(project.revision)
    }

    pub(super) async fn set_active_project(&self, project_id: Uuid) {
        *self.active_project_id.lock().await = Some(project_id);
    }

    async fn validate_story_camera(
        &self,
        clip: &StoryClipInput,
        dynamic_hosts: &mut Vec<CinematicReplayHost>,
    ) -> Result<Option<vibe_cs_application::CameraPreview>, String> {
        clip.validate_camera_design()?;
        if matches!(
            clip.camera_style,
            HlaeCameraStyle::Pov | HlaeCameraStyle::Free
        ) {
            return Ok(None);
        }
        if let Some(cinematic) = self
            .cinematic
            .iter()
            .chain(dynamic_hosts.iter())
            .find(|cinematic| cinematic.demo_id == clip.demo_id)
        {
            return cinematic.validate_story_camera(clip).await.map(Some);
        }
        let bundle = load_demos_evidence(&self.bridge, &[clip.demo_id]).await?;
        dynamic_hosts.extend(bundle.cinematic);
        let cinematic = dynamic_hosts
            .iter()
            .find(|cinematic| cinematic.demo_id == clip.demo_id)
            .ok_or_else(|| {
                format!(
                    "clip '{}' has no cinematic evidence host for its Demo; use pov",
                    clip.name
                )
            })?;
        cinematic.validate_story_camera(clip).await.map(Some)
    }

    async fn read_cinematic_scenes(&self, highlight_ids: &[String]) -> Result<Value, String> {
        let mut scenes = Vec::new();
        for cinematic in &self.cinematic {
            let supplied = cinematic.read_cinematic_context(highlight_ids).await?;
            scenes.extend(
                supplied
                    .get("scenes")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        if scenes.is_empty() {
            let prefix_demos: Vec<Uuid> = highlight_ids
                .iter()
                .filter_map(|id| id.split(':').next())
                .filter_map(|prefix| Uuid::parse_str(prefix).ok())
                .collect();
            if !prefix_demos.is_empty() {
                let bundle = load_demos_evidence(&self.bridge, &prefix_demos).await?;
                for cinematic in &bundle.cinematic {
                    let supplied = cinematic.read_cinematic_context(highlight_ids).await?;
                    scenes.extend(
                        supplied
                            .get("scenes")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .cloned(),
                    );
                }
            }
        }
        Ok(json!({ "scenes": scenes }))
    }

    async fn read_delivery_state(
        &self,
        project: &vibe_cs_domain::Project,
        input: &Value,
    ) -> Result<Value, String> {
        let delivery = ProjectDelivery::resolve(&self.bridge.storage, project.clone())
            .await
            .map_err(|error| format!("unable to resolve Project Delivery Gate: {error}"))?;
        let ready = delivery.is_ready();
        let blockers = delivery
            .blockers
            .into_iter()
            .map(|(clip_id, state)| json!({ "clip_id": clip_id, "state": state }))
            .collect::<Vec<_>>();
        let delivery_gate = json!({
            "project_id": project.id,
            "revision": project.revision,
            "ready": ready,
            "blockers": blockers,
        });
        let latest_export = self
            .bridge
            .storage
            .list_export_jobs_limited(Some(project.id), 1)
            .await
            .map_err(|error| format!("unable to read Project exports: {error}"))?
            .into_iter()
            .next();
        let latest_export = match latest_export {
            None => Value::Null,
            Some(record) => {
                let present = std::path::Path::new(&record.job.output_path).exists();
                json!({
                    "id": record.job.id,
                    "project_id": record.job.project_id,
                    "project_revision": record.job.project_revision,
                    "status": record.job.status,
                    "progress": record.job.progress,
                    "path": record.job.output_path,
                    "error": record.job.error,
                    "availability": if present { "present" } else { "missing" },
                })
            }
        };
        let matches_current_revision = latest_export
            .get("project_revision")
            .and_then(Value::as_u64)
            .is_some_and(|export_rev| export_rev == project.revision);
        let mut response = json!({
            "projectId": project.id,
            "projectRevision": project.revision,
            "deliveryGate": delivery_gate,
            "latestExport": latest_export,
            "matchesCurrentRevision": matches_current_revision,
            "context": { "detail": "delivery" },
        });
        if input
            .get("includeOutputs")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            response["outputs"] = self
                .dispatch_call(
                    DesktopMethod::Get,
                    format!("/outputs?project_id={}&page_size=20", project.id),
                    None,
                )
                .await
                .unwrap_or(Value::Null);
        }
        if input
            .get("includeActivities")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            response["activities"] = self
                .dispatch_call(
                    DesktopMethod::Get,
                    format!("/activities?project_id={}&page_size=20", project.id),
                    None,
                )
                .await
                .unwrap_or(Value::Null);
        }
        if input
            .get("includeEnvironment")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            response["quickCheck"] = self
                .dispatch_call(DesktopMethod::Get, "/config/quick-check".to_owned(), None)
                .await
                .unwrap_or(Value::Null);
            response["hlaeStatus"] = self
                .dispatch_call(DesktopMethod::Get, "/hlae/status".to_owned(), None)
                .await
                .unwrap_or(Value::Null);
        }
        Ok(response)
    }
}

#[async_trait]
impl AgentToolHost for DesktopAgentToolHost {
    async fn read_workspace(&self, input: &Value) -> Result<Value, String> {
        let detail = input
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or("summary");
        if detail == "app_overview" {
            let overview = app_overview_context(&self.bridge.storage).await?;
            return Ok(json!({
                "workspace": self.workspace,
                "appOverview": overview,
                "activeProjectId": *self.active_project_id.lock().await,
                "context": { "detail": "app_overview" }
            }));
        }
        let maybe_project_id = input
            .get("projectId")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .or(*self.active_project_id.lock().await);
        let Some(project_id) = maybe_project_id else {
            let overview = app_overview_context(&self.bridge.storage).await?;
            return Ok(json!({
                "workspace": self.workspace,
                "project": Value::Null,
                "appOverview": overview,
                "context": {
                    "detail": "app_overview",
                    "next": "No Project is currently active. Use manage_demos to inspect Demos, or manage_projects(action='create_project') / manage_projects(action='list_projects') to create or open a Project."
                }
            }));
        };
        let project = self
            .bridge
            .storage
            .get_project(project_id)
            .await
            .map_err(|error| format!("unable to read Project: {error}"))?
            .ok_or_else(|| "Project does not exist".to_owned())?;
        match detail {
            "assets" => workspace_assets(&self.bridge.storage, &project, input).await,
            "delivery" => self.read_delivery_state(&project, input).await,
            "recorded_clips" => {
                let clips = self
                    .bridge
                    .storage
                    .list_recorded_clips_limited(64)
                    .await
                    .map_err(|error| format!("unable to read recorded clips: {error}"))?;
                Ok(json!({
                    "projectId": project.id,
                    "projectRevision": project.revision,
                    "recordedClips": { "items": clips },
                    "context": { "detail": "recorded_clips" }
                }))
            }
            "change_history" => {
                let groups = self
                    .bridge
                    .storage
                    .list_project_change_groups(project.id, 32)
                    .await
                    .map_err(|error| format!("unable to read Project Change Groups: {error}"))?;
                let items = groups
                    .into_iter()
                    .rev()
                    .take(32)
                    .map(|group| {
                        json!({
                            "id": group.id,
                            "fromRevision": group.from_revision,
                            "toRevision": group.to_revision,
                            "author": group.author,
                            "status": group.status,
                            "summary": group.summary,
                            "revertsChangeGroupId": group.reverts_change_group_id,
                            "createdAt": group.created_at,
                        })
                    })
                    .collect::<Vec<_>>();
                Ok(json!({
                    "projectId": project.id,
                    "projectRevision": project.revision,
                    "changeGroups": items,
                    "context": { "detail": "change_history" }
                }))
            }
            "coverage" => workspace_event_coverage(&self.bridge.storage, &project, input).await,
            _ => {
                let mut workspace = self.workspace.clone();
                if let Some(object) = workspace.as_object_mut() {
                    object.insert(
                        "resources".to_owned(),
                        json!({
                            "demoIds": project_demo_ids(&project),
                            "projectId": project.id,
                            "projectRevision": project.revision,
                        }),
                    );
                }
                workspace_context(&workspace, &project, input)
            }
        }
    }

    async fn read_demo_evidence(&self, input: &Value) -> Result<Value, String> {
        let section = input
            .get("section")
            .and_then(Value::as_str)
            .unwrap_or("highlights");
        if section == "cinematic_scenes" {
            let ids = input
                .get("highlightIds")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect::<Vec<_>>()
                })
                .filter(|ids| !ids.is_empty())
                .ok_or("highlightIds array is required for section='cinematic_scenes'")?;
            return self.read_cinematic_scenes(&ids).await;
        }
        if section == "clip_camera_preview" {
            let project_id = self.resolve_target_project(input).await?;
            let clip_id = input
                .get("clipId")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or("clipId is required for section='clip_camera_preview'")?;
            let revision = self.resolve_revision(project_id, input).await?;
            return self
                .dispatch_call(
                    DesktopMethod::Post,
                    format!("/projects/{project_id}/clips/{clip_id}/camera-preview"),
                    Some(json!({ "revision": revision })),
                )
                .await;
        }
        if section == "round_spatial" {
            let round = input
                .get("round")
                .and_then(Value::as_u64)
                .and_then(|r| u32::try_from(r).ok())
                .ok_or("round is required for section='round_spatial'")?;
            let demo_id = input
                .get("demoId")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .or_else(|| self.cinematic.first().map(|c| c.demo_id))
                .ok_or("demoId is required for section='round_spatial'")?;
            let player_id = input.get("playerId").and_then(Value::as_str);
            let start_tick = input.get("startTick").and_then(Value::as_u64);
            let end_tick = input.get("endTick").and_then(Value::as_u64);
            if let Some(existing) = self.cinematic.iter().find(|c| c.demo_id == demo_id) {
                return existing
                    .read_round_spatial(round, player_id, start_tick, end_tick)
                    .await;
            }
            let bundle = load_demos_evidence(&self.bridge, &[demo_id]).await?;
            let host = bundle
                .cinematic
                .first()
                .ok_or("Demo replay host unavailable")?;
            return host
                .read_round_spatial(round, player_id, start_tick, end_tick)
                .await;
        }

        let requested_demo_ids: Vec<Uuid> = input
            .get("demoIds")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                    .collect()
            })
            .unwrap_or_default();

        if section == "heatmap" {
            let target_demo = requested_demo_ids
                .first()
                .copied()
                .or_else(|| {
                    input
                        .get("demoId")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                })
                .or_else(|| {
                    self.workspace
                        .get("activeDemoId")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                })
                .or_else(|| {
                    self.evidence
                        .get("demo_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                })
                .ok_or("pass demoId or demoIds for section='heatmap'")?;
            let points = self
                .dispatch_call(
                    DesktopMethod::Get,
                    format!("/demos/{target_demo}/heatmap"),
                    None,
                )
                .await?;
            let sample = points
                .as_array()
                .map(|arr| arr.iter().take(200).cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            return Ok(json!({
                "demoId": target_demo,
                "section": "heatmap",
                "totalPoints": points.as_array().map_or(0, Vec::len),
                "points": sample,
            }));
        }

        if !requested_demo_ids.is_empty() {
            let preloaded_demo = self
                .evidence
                .get("demo_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            let all_preloaded = requested_demo_ids.len() == 1
                && preloaded_demo == Some(requested_demo_ids[0])
                && !self.evidence.is_null();
            if !all_preloaded {
                let bundle = load_demos_evidence(&self.bridge, &requested_demo_ids).await?;
                return vibe_cs_agent::query_demo_evidence(&bundle.evidence, input);
            }
        } else if self.evidence.is_null() {
            if let Some(active_project) = *self.active_project_id.lock().await
                && let Ok(Some(project)) = self.bridge.storage.get_project(active_project).await
            {
                let ids = project_demo_ids(&project);
                if !ids.is_empty() {
                    let bundle = load_demos_evidence(&self.bridge, &ids).await?;
                    return vibe_cs_agent::query_demo_evidence(&bundle.evidence, input);
                }
            }
            if let Some(active_demo) = self
                .workspace
                .get("activeDemoId")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                let bundle = load_demos_evidence(&self.bridge, &[active_demo]).await?;
                return vibe_cs_agent::query_demo_evidence(&bundle.evidence, input);
            }
        }

        vibe_cs_agent::query_demo_evidence(&self.evidence, input)
    }

    async fn edit_project(&self, mut input: Value) -> Result<Value, String> {
        if input.get("operations").is_some() {
            normalize_patch_markers_in_place(&mut input);
            let project_id = self.resolve_target_project(&input).await?;
            let base_revision = self.resolve_revision(project_id, &input).await?;
            let parsed: AgentProjectPatchInput = serde_json::from_value(input)
                .map_err(|error| format!("invalid Project Patch: {error}"))?;
            self.set_active_project(project_id).await;
            let patch = ProjectPatch {
                project_id,
                base_revision: parsed.base_revision.unwrap_or(base_revision),
                scope: parsed.scope.unwrap_or(ProjectPatchScope::Project),
                author: ProjectChangeAuthor::Agent {
                    session_id: self.session_id,
                    turn_id: self.turn_id,
                },
                reverts_change_group_id: None,
                summary: parsed.summary,
                operations: parsed.operations,
            };
            return apply_agent_patch(&self.bridge.storage, patch).await;
        }
        self.handle_edit_timeline_convenience(input).await
    }

    async fn replace_story_timeline(&self, input: Value) -> Result<Value, String> {
        let project_id = self.resolve_target_project(&input).await?;
        let parsed: ReplaceStoryTimelineInput = serde_json::from_value(input)
            .map_err(|error| format!("invalid story timeline: {error}"))?;
        self.set_active_project(project_id).await;
        let project = self
            .bridge
            .storage
            .get_project(project_id)
            .await
            .map_err(|error| format!("unable to read Project: {error}"))?
            .ok_or_else(|| "Project does not exist".to_owned())?;
        if let Some(expected) = parsed.base_revision
            && project.revision != expected
        {
            return Err(format!(
                "Project revision changed: expected {expected}, current {}",
                project.revision
            ));
        }
        let recording_defaults = self
            .bridge
            .storage
            .get_config()
            .await
            .map_err(|error| format!("unable to read Recording Defaults: {error}"))?
            .unwrap_or_default()
            .recording;
        let mut compatible_takes = story_take_candidates(&project);
        let mut timeline_start = 0.0;
        let mut clips = Vec::with_capacity(parsed.clips.len());
        let mut camera_diagnostics = Vec::new();
        let mut dynamic_hosts = Vec::new();
        let mut needed_demos = project.document.settings.source_demo_ids.clone();
        for clip in parsed.clips {
            if !needed_demos.contains(&clip.demo_id)
                && needed_demos.len() < vibe_cs_domain::MAX_PROJECT_SOURCE_DEMOS
            {
                needed_demos.push(clip.demo_id);
            }
            let camera_preview = self
                .validate_story_camera(&clip, &mut dynamic_hosts)
                .await?;
            let timeline_clip = reuse_compatible_story_take(
                clip.into_timeline_clip(timeline_start),
                &mut compatible_takes,
                &recording_defaults,
            )?;
            if let Some(preview) = camera_preview {
                camera_diagnostics.push(json!({
                    "clipId": timeline_clip.id,
                    "inspection": preview.plan.as_ref().map(vibe_cs_application::CameraPlan::inspection),
                }));
            }
            timeline_start += timeline_clip.placement.duration;
            clips.push(timeline_clip);
        }
        let coverage =
            timeline_event_coverage(&self.bridge.storage, &clips.iter().collect::<Vec<_>>())
                .await?;
        let mut operations = Vec::new();
        let scope = if needed_demos == project.document.settings.source_demo_ids {
            ProjectPatchScope::Track {
                track_id: project.document.story_track_id,
            }
        } else {
            let mut settings = project.document.settings.clone();
            settings.source_demo_ids = needed_demos;
            operations.push(ProjectEditOperation::ReplaceSettings { settings });
            ProjectPatchScope::Project
        };
        operations.push(ProjectEditOperation::ReplaceTrackClips {
            track_id: project.document.story_track_id,
            clips,
        });
        let patch = ProjectPatch {
            project_id: project.id,
            base_revision: project.revision,
            scope,
            author: ProjectChangeAuthor::Agent {
                session_id: self.session_id,
                turn_id: self.turn_id,
            },
            reverts_change_group_id: None,
            summary: parsed.summary,
            operations,
        };
        let mut result = apply_agent_patch(&self.bridge.storage, patch).await?;
        result["eventCoverage"] = coverage;
        result["cameraDiagnostics"] = json!(camera_diagnostics);
        Ok(result)
    }

    async fn manage_demos(&self, input: Value) -> Result<Value, String> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(
            action,
            "start_analysis"
                | "analysis_status"
                | "get_status"
                | "cancel_analysis"
                | "generate_tactical_review"
        ) {
            return self.handle_manage_demo_analysis(input).await;
        }
        if matches!(
            action,
            "search_cosmetics"
                | "search_catalog"
                | "inspect_demo_cosmetics"
                | "list_cosmetic_plans"
                | "list_plans"
                | "save_cosmetic_plan"
                | "save_plan"
                | "delete_cosmetic_plan"
                | "delete_plan"
        ) {
            return self.handle_manage_cosmetics(input).await;
        }
        self.handle_query_demos_and_library(input).await
    }

    async fn manage_players_and_reviews(&self, input: Value) -> Result<Value, String> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(
            action,
            "list_tags"
                | "create_tag"
                | "update_tag"
                | "delete_tag"
                | "get_metadata"
                | "set_metadata"
                | "batch_demo_metadata"
        ) {
            return self.handle_manage_review_notes_and_tags(input).await;
        }
        self.handle_query_players_and_lineups(input).await
    }

    async fn manage_projects(&self, input: Value) -> Result<Value, String> {
        self.handle_manage_projects(input).await
    }

    async fn manage_media(&self, input: Value) -> Result<Value, String> {
        self.handle_manage_media_and_audio(input).await
    }

    async fn control_workspace_ui(&self, input: Value) -> Result<Value, String> {
        Self::handle_control_workspace_ui(&input)
    }
}
