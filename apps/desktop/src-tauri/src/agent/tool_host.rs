use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_agent::AgentToolHost;
use vibe_cs_domain::{
    HlaeCameraStyle, ProjectChangeAuthor, ProjectEditOperation, ProjectPatch, ProjectPatchScope,
};

use crate::{
    agent_context::{
        timeline_event_coverage, workspace_assets, workspace_context, workspace_event_coverage,
    },
    bridge::{DesktopCall, DesktopMethod},
};

use super::{
    cinematic::CinematicReplayHost,
    evidence::project_demo_ids,
    story::{
        AgentProjectPatchInput, ReplaceStoryTimelineInput, StoryClipInput, apply_agent_patch,
        reuse_compatible_story_take, story_take_candidates,
    },
    types::AgentBridge,
};

#[derive(Debug)]
pub(super) struct DesktopAgentToolHost {
    pub(super) cinematic: Vec<CinematicReplayHost>,
    pub(super) evidence: Value,
    pub(super) workspace: Value,
    pub(super) bridge: AgentBridge,
    pub(super) project_id: Uuid,
    pub(super) session_id: Uuid,
    pub(super) turn_id: Uuid,
}

impl DesktopAgentToolHost {
    async fn validate_story_camera(
        &self,
        clip: &StoryClipInput,
    ) -> Result<Option<vibe_cs_application::CameraPreview>, String> {
        clip.validate_camera_design()?;
        if matches!(clip.camera_style, HlaeCameraStyle::Pov) {
            return Ok(None);
        }
        let cinematic = self
            .cinematic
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
}

#[async_trait]
impl AgentToolHost for DesktopAgentToolHost {
    async fn read_workspace(&self, input: &Value) -> Result<Value, String> {
        let project = self
            .bridge
            .storage
            .get_project(self.project_id)
            .await
            .map_err(|error| format!("unable to read Project: {error}"))?
            .ok_or_else(|| "Project does not exist".to_owned())?;
        if input.get("detail").and_then(Value::as_str) == Some("assets") {
            return workspace_assets(&self.bridge.storage, &project, input).await;
        }
        if input.get("detail").and_then(Value::as_str) == Some("coverage") {
            return workspace_event_coverage(&self.bridge.storage, &project, input).await;
        }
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

    async fn read_demo_evidence(&self, input: &Value) -> Result<Value, String> {
        vibe_cs_agent::query_demo_evidence(&self.evidence, input)
    }

    async fn read_cinematic_context(&self, highlight_ids: &[String]) -> Result<Value, String> {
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
        Ok(json!({"scenes":scenes}))
    }

    async fn read_project_delivery(&self, input: &Value) -> Result<Value, String> {
        let requested_project_id = input
            .get("projectId")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| "Project delivery requires one valid projectId".to_owned())?;
        if requested_project_id != self.project_id {
            return Err("Project delivery query targets another Project".to_owned());
        }
        let delivery_gate = self
            .bridge
            .dispatcher
            .dispatch(DesktopCall {
                method: DesktopMethod::Get,
                path: format!("/projects/{requested_project_id}/delivery-gate"),
                body: None,
            })
            .await
            .map_err(|error| format!("unable to read Project Delivery Gate: {error:?}"))?;
        let latest_export = self
            .bridge
            .storage
            .list_export_jobs_limited(Some(requested_project_id), 1)
            .await
            .map_err(|error| format!("unable to read Project exports: {error}"))?
            .into_iter()
            .next();
        let latest_export = match latest_export {
            None => Value::Null,
            Some(record) => {
                let export_id = record.job.id.to_string();
                let project_id = requested_project_id.to_string();
                let page = self
                    .bridge
                    .dispatcher
                    .dispatch(DesktopCall {
                        method: DesktopMethod::Get,
                        path: format!("/outputs?kind=export&search={}&page_size=1", record.job.id),
                        body: None,
                    })
                    .await
                    .map_err(|error| format!("unable to inspect latest export: {error:?}"))?;
                page.get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .find(|item| {
                        item.get("id").and_then(Value::as_str) == Some(export_id.as_str())
                            && item.get("project_id").and_then(Value::as_str)
                                == Some(project_id.as_str())
                    })
                    .cloned()
                    .unwrap_or_else(|| {
                        json!({
                            "id": record.job.id,
                            "project_id": record.job.project_id,
                            "project_revision": record.job.project_revision,
                            "status": record.job.status,
                            "progress": record.job.progress,
                            "path": record.job.output_path,
                            "error": record.job.error,
                            "availability": "unknown",
                            "media": null,
                        })
                    })
            }
        };
        let matches_current_revision = latest_export
            .get("project_revision")
            .and_then(Value::as_u64)
            .zip(delivery_gate.get("revision").and_then(Value::as_u64))
            .is_some_and(|(export_revision, head_revision)| export_revision == head_revision);
        Ok(json!({
            "projectId": requested_project_id,
            "deliveryGate": delivery_gate,
            "latestExport": latest_export,
            "matchesCurrentRevision": matches_current_revision,
            "evidenceBoundary":"File existence, metadata and revision checks can confirm export success; they do not verify visible kills, title/subtitle content or audio/video synchronization.",
        }))
    }

    async fn apply_project_patch(&self, input: Value) -> Result<Value, String> {
        let input: AgentProjectPatchInput = serde_json::from_value(input)
            .map_err(|error| format!("invalid Project Patch: {error}"))?;
        if input.project_id != self.project_id {
            return Err("Project Patch targets another Project".to_owned());
        }
        let patch = ProjectPatch {
            project_id: input.project_id,
            base_revision: input.base_revision,
            scope: input.scope,
            author: ProjectChangeAuthor::Agent {
                session_id: self.session_id,
                turn_id: self.turn_id,
            },
            reverts_change_group_id: None,
            summary: input.summary,
            operations: input.operations,
        };
        apply_agent_patch(&self.bridge.storage, patch).await
    }

    async fn replace_story_timeline(&self, input: Value) -> Result<Value, String> {
        let input: ReplaceStoryTimelineInput = serde_json::from_value(input)
            .map_err(|error| format!("invalid story timeline: {error}"))?;
        if input.project_id != self.project_id {
            return Err("story timeline targets another Project".to_owned());
        }
        let project = self
            .bridge
            .storage
            .get_project(input.project_id)
            .await
            .map_err(|error| format!("unable to read Project: {error}"))?
            .ok_or_else(|| "Project does not exist".to_owned())?;
        if project.revision != input.base_revision {
            return Err(format!(
                "Project revision changed: expected {}, current {}",
                input.base_revision, project.revision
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
        let mut clips = Vec::with_capacity(input.clips.len());
        let mut camera_diagnostics = Vec::new();
        for clip in input.clips {
            let camera_preview = self.validate_story_camera(&clip).await?;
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
        let patch = ProjectPatch {
            project_id: project.id,
            base_revision: project.revision,
            scope: ProjectPatchScope::Track {
                track_id: project.document.story_track_id,
            },
            author: ProjectChangeAuthor::Agent {
                session_id: self.session_id,
                turn_id: self.turn_id,
            },
            reverts_change_group_id: None,
            summary: input.summary,
            operations: vec![ProjectEditOperation::ReplaceTrackClips {
                track_id: project.document.story_track_id,
                clips,
            }],
        };
        let mut result = apply_agent_patch(&self.bridge.storage, patch).await?;
        result["eventCoverage"] = coverage;
        result["cameraDiagnostics"] = json!(camera_diagnostics);
        Ok(result)
    }
}
