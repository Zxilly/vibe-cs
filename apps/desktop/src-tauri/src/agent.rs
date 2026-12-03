use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Weak},
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{State, ipc::Channel};
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;
use vibe_cs_agent::{
    AgentConfig as EmbeddedAgentConfig, AgentProviderProtocol as EmbeddedAgentProviderProtocol,
    AgentRequest as EmbeddedAgentRequest, AgentStreamEvent as EmbeddedAgentStreamEvent,
    AgentToolHost, Cancellation,
};
use vibe_cs_domain::{
    AGENT_SESSION_MAX_CONTENT_CHARS, AGENT_SESSION_MAX_TOOL_CALLS, AgentSessionEntry,
    AgentToolCall as DomainAgentToolCall, AgentToolCallStatus, AgentTurnMetadata, AgentTurnStatus,
    AgentTurnUpdate, AnalysisRunStatus, CaptureIntent, HlaeCameraStyle, LlmParameterStyle,
    ProjectChangeAuthor, ProjectEditLease, ProjectEditOperation, ProjectPatch, ProjectPatchScope,
    RecordingPresentation, RecordingVoicePolicy, RoundReplayArtifact, TimelineClip,
    TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement, Transform,
};
use vibe_cs_storage::ProjectLeaseAcquire;

use crate::{
    agent_context::{
        demo_evidence_with_capture_bounds, model_history, timeline_event_coverage, turn_context,
        workspace_assets, workspace_context, workspace_event_coverage,
    },
    bridge::{DesktopBridge, DesktopCall, DesktopMethod},
};

const TEXT_DELTA_BATCH_BYTES: usize = 256;
const ROUND_REPLAY_ENVELOPE_BYTES: usize = 12;
const MAXIMUM_CINEMATIC_SAMPLES: usize = 16;

#[derive(Debug, Clone)]
struct CinematicHighlight {
    id: String,
    round: u32,
    start_tick: u64,
    end_tick: u64,
    player_id: String,
    engagements: Vec<CinematicEngagement>,
}

#[derive(Debug, Clone)]
struct CinematicEngagement {
    tick: u64,
    target_id: String,
    target_position: [f64; 3],
}

#[derive(Debug)]
struct CinematicReplayHost {
    storage: vibe_cs_storage::Storage,
    dispatcher: DesktopBridge,
    demo_id: Uuid,
    map_name: String,
    highlights: HashMap<String, CinematicHighlight>,
    replay_cache: Mutex<HashMap<u32, Arc<RoundReplayArtifact>>>,
}

impl CinematicReplayHost {
    fn new(
        storage: vibe_cs_storage::Storage,
        dispatcher: DesktopBridge,
        demo_id: Uuid,
        analysis: &Value,
        namespace_ids: bool,
    ) -> Self {
        let highlights = analysis
            .get("highlights")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|highlight| {
                let source_id = highlight.get("id")?.as_str()?.to_owned();
                let id = if namespace_ids {
                    format!("{demo_id}:{source_id}")
                } else {
                    source_id
                };
                let round = u32::try_from(highlight.get("round")?.as_u64()?).ok()?;
                let start_tick = highlight.get("start_tick")?.as_u64()?;
                let end_tick = highlight.get("end_tick")?.as_u64()?;
                let player_id = highlight.get("player_id")?.as_str()?.to_owned();
                let engagements = analysis
                    .get("rounds")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .find(|candidate| {
                        candidate.get("number").and_then(Value::as_u64) == Some(u64::from(round))
                    })
                    .and_then(|value| value.get("events"))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|event| {
                        let tick = event.get("tick")?.as_u64()?;
                        (event.get("kind").and_then(Value::as_str) == Some("kill")
                            && event.get("actor").and_then(Value::as_str)
                                == Some(player_id.as_str())
                            && tick >= start_tick
                            && tick <= end_tick)
                            .then_some(())?;
                        Some(CinematicEngagement {
                            tick,
                            target_id: event.get("target")?.as_str()?.to_owned(),
                            target_position: json_position(event.get("position")?)?,
                        })
                    })
                    .collect();
                let descriptor = CinematicHighlight {
                    id,
                    round,
                    start_tick,
                    end_tick,
                    player_id,
                    engagements,
                };
                Some((descriptor.id.clone(), descriptor))
            })
            .collect();
        Self {
            storage,
            dispatcher,
            demo_id,
            map_name: analysis
                .get("map_name")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            highlights,
            replay_cache: Mutex::new(HashMap::new()),
        }
    }

    async fn round_replay(&self, round: u32) -> Result<Arc<RoundReplayArtifact>, String> {
        if let Some(cached) = self.replay_cache.lock().await.get(&round).cloned() {
            return Ok(cached);
        }
        let runs = self
            .storage
            .list_analysis_runs(self.demo_id)
            .await
            .map_err(|error| format!("unable to list analysis runs: {error}"))?;
        let run = runs
            .into_iter()
            .filter(|run| run.status == AnalysisRunStatus::Completed)
            .max_by_key(|run| run.created_at)
            .ok_or_else(|| {
                "no completed analysis run is available for replay evidence".to_owned()
            })?;
        let path = format!("/analysis-runs/{}/replay/rounds/{round}/replay.bin", run.id);
        let bytes = self
            .dispatcher
            .dispatch_binary(&path)
            .await
            .map_err(|error| format!("unable to read selected-round replay: {error:?}"))?;
        let artifact = decode_round_replay_envelope(&bytes)?;
        if artifact.metadata.producer_run_id != run.id
            || artifact.metadata.demo_id != self.demo_id
            || artifact.metadata.round != round
        {
            return Err("selected-round replay identity does not match the request".to_owned());
        }
        let artifact = Arc::new(artifact);
        self.replay_cache
            .lock()
            .await
            .insert(round, artifact.clone());
        Ok(artifact)
    }

    async fn validate_story_camera(
        &self,
        clip: &StoryClipInput,
    ) -> Result<vibe_cs_application::CameraPreview, String> {
        let highlight_id = clip.highlight_id.as_deref().ok_or_else(|| {
            format!(
                "clip '{}' requires highlightId before using a non-POV camera",
                clip.name
            )
        })?;
        let namespaced = format!("{}:{highlight_id}", self.demo_id);
        let highlight = self
            .highlights
            .get(highlight_id)
            .or_else(|| self.highlights.get(&namespaced))
            .ok_or_else(|| {
                format!(
                    "clip '{}' references highlightId that is not in the current Demo evidence",
                    clip.name
                )
            })?;
        if clip.player_id != highlight.player_id {
            return Err(format!(
                "clip '{}' playerId does not match the verified highlight player",
                clip.name
            ));
        }
        let capture = clip
            .capture_intent()
            .into_recording_request(Uuid::nil(), &clip.name);
        let response = self
            .dispatcher
            .dispatch(DesktopCall {
                method: DesktopMethod::Post,
                path: "/camera-preview".to_owned(),
                body: Some(json!({"capture": capture})),
            })
            .await
            .map_err(|error| {
                format!(
                    "unable to inspect camera for clip '{}': {error:?}",
                    clip.name
                )
            })?;
        serde_json::from_value(response).map_err(|error| format!("invalid camera preview: {error}"))
    }
}

impl CinematicReplayHost {
    async fn read_cinematic_context(&self, highlight_ids: &[String]) -> Result<Value, String> {
        let mut scenes = Vec::new();
        for id in highlight_ids {
            let Some(highlight) = self.highlights.get(id) else {
                continue;
            };
            match self.round_replay(highlight.round).await {
                Ok(artifact) => {
                    let mut scene = cinematic_scene_from_replay(highlight, &artifact);
                    if let Some(object) = scene.as_object_mut() {
                        object.insert("demoId".to_owned(), json!(self.demo_id));
                        object.insert("mapName".to_owned(), json!(self.map_name));
                    }
                    scenes.push(scene);
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        highlight_id = %highlight.id,
                        round = highlight.round,
                        "selected-round replay unavailable; Agent will fall back to persisted event evidence or player POV"
                    );
                }
            }
        }
        Ok(json!({ "scenes": scenes }))
    }
}

#[derive(Debug)]
struct DesktopAgentToolHost {
    cinematic: Vec<CinematicReplayHost>,
    evidence: Value,
    workspace: Value,
    bridge: AgentBridge,
    project_id: Uuid,
    session_id: Uuid,
    turn_id: Uuid,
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
        let mut compatible_takes = story_take_candidates(&project);
        let mut timeline_start = 0.0;
        let mut clips = Vec::with_capacity(input.clips.len());
        let mut camera_diagnostics = Vec::new();
        for clip in input.clips {
            let camera_preview = self.validate_story_camera(&clip).await?;
            let timeline_clip = reuse_compatible_story_take(
                clip.into_timeline_clip(timeline_start),
                &mut compatible_takes,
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AgentProjectPatchInput {
    project_id: Uuid,
    base_revision: u64,
    summary: String,
    scope: ProjectPatchScope,
    operations: Vec<ProjectEditOperation>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReplaceStoryTimelineInput {
    project_id: Uuid,
    base_revision: u64,
    summary: String,
    clips: Vec<StoryClipInput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoryClipInput {
    name: String,
    demo_id: Uuid,
    #[serde(default)]
    highlight_id: Option<String>,
    player_id: String,
    start_tick: u64,
    end_tick: u64,
    #[serde(default)]
    pre_roll_seconds: f64,
    #[serde(default)]
    post_roll_seconds: f64,
    duration_seconds: f64,
    #[serde(default)]
    source_in_seconds: f64,
    camera_style: HlaeCameraStyle,
    camera_intent: StoryCameraIntent,
    rationale: String,
    #[serde(default)]
    presentation: Option<StoryPresentationInput>,
}

impl StoryClipInput {
    fn validate_camera_design(&self) -> Result<(), String> {
        if !self.camera_intent.supports(self.camera_style) {
            return Err(format!(
                "clip '{}' camera style does not express its camera intent: {} allows styles {}, received {}",
                self.name,
                json!(self.camera_intent),
                json!(self.camera_intent.allowed_styles()),
                json!(self.camera_style)
            ));
        }
        if self.rationale.trim().chars().count() < 8 {
            return Err(format!(
                "clip '{}' camera rationale must explain a concrete map-space purpose",
                self.name
            ));
        }
        Ok(())
    }

    fn capture_intent(&self) -> CaptureIntent {
        CaptureIntent {
            demo_id: self.demo_id,
            highlight_id: self
                .highlight_id
                .as_deref()
                .map(|id| canonical_highlight_id(self.demo_id, id)),
            player_id: self.player_id.clone(),
            start_tick: self.start_tick,
            end_tick: self.end_tick,
            pre_roll_seconds: self.pre_roll_seconds,
            post_roll_seconds: self.post_roll_seconds,
            victim_pov: false,
            camera_style: self.camera_style,
            presentation: self.presentation.map(Into::into),
        }
    }

    fn into_timeline_clip(self, start: f64) -> TimelineClip {
        let capture_intent = self.capture_intent();
        TimelineClip {
            id: Uuid::new_v4(),
            name: self.name,
            capture_intent: Some(capture_intent),
            material: TimelineClipMaterial::Planned,
            placement: TimelinePlacement {
                start,
                duration: self.duration_seconds,
                source_in: self.source_in_seconds,
                source_out: self.source_in_seconds + self.duration_seconds,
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
            metadata: json!({
                "camera_intent": self.camera_intent,
                "camera_rationale": self.rationale,
            }),
            group_id: None,
            link_group_id: None,
            keyframes: Vec::new(),
            speed_segments: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoryCameraIntent {
    PlayerPov,
    EstablishLocation,
    FollowEntry,
    RevealDuel,
    HoldCrossfire,
    RiseAfterClimax,
    TransitionThroughSpace,
}

impl StoryCameraIntent {
    const ALL: [Self; 7] = [
        Self::PlayerPov,
        Self::EstablishLocation,
        Self::FollowEntry,
        Self::RevealDuel,
        Self::HoldCrossfire,
        Self::RiseAfterClimax,
        Self::TransitionThroughSpace,
    ];

    fn allowed_styles(self) -> Vec<HlaeCameraStyle> {
        [
            HlaeCameraStyle::Pov,
            HlaeCameraStyle::Orbit,
            HlaeCameraStyle::Dolly,
            HlaeCameraStyle::Static,
            HlaeCameraStyle::Tracking,
            HlaeCameraStyle::Crane,
            HlaeCameraStyle::Flyby,
        ]
        .into_iter()
        .filter(|style| self.supports(*style))
        .collect()
    }

    const fn supports(self, style: HlaeCameraStyle) -> bool {
        match self {
            Self::PlayerPov => matches!(style, HlaeCameraStyle::Pov),
            Self::EstablishLocation => {
                matches!(style, HlaeCameraStyle::Static | HlaeCameraStyle::Crane)
            }
            Self::FollowEntry => {
                matches!(style, HlaeCameraStyle::Tracking | HlaeCameraStyle::Dolly)
            }
            Self::RevealDuel => {
                matches!(style, HlaeCameraStyle::Dolly | HlaeCameraStyle::Orbit)
            }
            Self::HoldCrossfire => matches!(style, HlaeCameraStyle::Static),
            Self::RiseAfterClimax => matches!(style, HlaeCameraStyle::Crane),
            Self::TransitionThroughSpace => matches!(style, HlaeCameraStyle::Flyby),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoryPresentationInput {
    camera_fov: f64,
    viewmodel_fov: f64,
    flash_alpha: u8,
    show_hud: bool,
    show_radar: bool,
    voice: RecordingVoicePolicy,
}

impl From<StoryPresentationInput> for RecordingPresentation {
    fn from(value: StoryPresentationInput) -> Self {
        Self {
            camera_fov: value.camera_fov,
            viewmodel_fov: value.viewmodel_fov,
            flash_alpha: value.flash_alpha,
            show_hud: value.show_hud,
            show_radar: value.show_radar,
            voice: value.voice,
        }
    }
}

fn story_take_candidates(project: &vibe_cs_domain::Project) -> HashMap<String, Vec<TimelineClip>> {
    let Some(story) = project
        .document
        .tracks
        .iter()
        .find(|track| track.id == project.document.story_track_id)
    else {
        return HashMap::new();
    };
    let mut candidates = HashMap::<String, Vec<TimelineClip>>::new();
    for clip in &story.clips {
        if let TimelineClipMaterial::Take {
            capture_fingerprint,
            ..
        } = &clip.material
        {
            candidates
                .entry(capture_fingerprint.clone())
                .or_default()
                .push(clip.clone());
        }
    }
    candidates
}

fn reuse_compatible_story_take(
    mut clip: TimelineClip,
    candidates: &mut HashMap<String, Vec<TimelineClip>>,
) -> Result<TimelineClip, String> {
    let fingerprint = clip
        .capture_intent
        .as_ref()
        .ok_or_else(|| "Story clip is missing its Capture Intent".to_owned())?
        .fingerprint()
        .map_err(|error| format!("unable to fingerprint Story clip: {error}"))?;
    let Some(available) = candidates.get_mut(&fingerprint) else {
        return Ok(clip);
    };
    let mut covering_index = None;
    for (index, existing) in available.iter().enumerate().rev() {
        let mut proposed = clip.clone();
        proposed.material = existing.material.clone();
        if proposed
            .materialization_state()
            .map_err(|error| format!("unable to check Story Take coverage: {error}"))?
            == vibe_cs_domain::TimelineClipMaterializationState::Recorded
        {
            covering_index = Some(index);
            break;
        }
    }
    let Some(index) = covering_index else {
        return Ok(clip);
    };
    let existing = available.remove(index);
    let TimelineClipMaterial::Take {
        take_id,
        asset_id,
        media_duration_seconds,
        ..
    } = existing.material
    else {
        return Ok(clip);
    };
    clip.id = existing.id;
    clip.placement.volume = existing.placement.volume;
    clip.placement.enabled = existing.placement.enabled;
    clip.transform = existing.transform;
    clip.effects = existing.effects;
    clip.transitions = existing.transitions;
    clip.text = existing.text;
    clip.group_id = existing.group_id;
    clip.link_group_id = existing.link_group_id;
    clip.keyframes = existing.keyframes;
    clip.speed_segments = existing.speed_segments;
    if let (Some(existing), Some(replanned)) =
        (existing.metadata.as_object(), clip.metadata.as_object_mut())
    {
        for (key, value) in existing {
            if key != "rationale" {
                replanned.insert(key.clone(), value.clone());
            }
        }
    }
    clip.with_recorded_take(take_id, asset_id, media_duration_seconds)
        .map_err(|error| format!("unable to reuse compatible Story Take: {error}"))
}

async fn apply_agent_patch(
    storage: &vibe_cs_storage::Storage,
    patch: ProjectPatch,
) -> Result<Value, String> {
    let (project, change_group) = storage
        .apply_project_patch(patch, Uuid::new_v4(), Utc::now())
        .await
        .map_err(|error| format!("unable to apply Project Patch: {error}"))?;
    Ok(json!({
        "status":"applied",
        "project":project,
        "changeGroup":change_group,
    }))
}

fn decode_round_replay_envelope(bytes: &[u8]) -> Result<RoundReplayArtifact, String> {
    if bytes.len() < ROUND_REPLAY_ENVELOPE_BYTES || &bytes[..4] != b"RRPL" {
        return Err("selected-round replay has an invalid envelope".to_owned());
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
    let payload_length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if version != vibe_cs_domain::ROUND_REPLAY_WIRE_VERSION
        || flags != 0
        || payload_length != bytes.len() - ROUND_REPLAY_ENVELOPE_BYTES
    {
        return Err("selected-round replay has an unsupported envelope".to_owned());
    }
    let artifact: RoundReplayArtifact =
        rmp_serde::from_slice(&bytes[ROUND_REPLAY_ENVELOPE_BYTES..])
            .map_err(|error| format!("invalid selected-round replay payload: {error}"))?;
    let start = artifact.frames.first().map_or(0, |frame| frame.tick);
    let end = artifact.frames.last().map_or(0, |frame| frame.tick);
    if !vibe_cs_domain::valid_replay_dynamic_props(&artifact.dynamic_props, start, end) {
        return Err("selected-round replay contains invalid map prop tracks".to_owned());
    }
    Ok(artifact)
}

fn cinematic_scene_from_replay(
    highlight: &CinematicHighlight,
    artifact: &RoundReplayArtifact,
) -> Value {
    let start_tick = highlight.start_tick.max(artifact.metadata.start_tick);
    let end_tick = highlight.end_tick.min(artifact.metadata.end_tick);
    let eligible = artifact
        .frames
        .iter()
        .filter(|frame| frame.tick >= start_tick && frame.tick <= end_tick)
        .filter(|frame| {
            frame
                .players
                .iter()
                .any(|player| player.steam_id == highlight.player_id)
        })
        .collect::<Vec<_>>();
    let spatial_frame_count = eligible.len();
    let recommended_style = if spatial_frame_count >= 4 {
        HlaeCameraStyle::Tracking
    } else {
        HlaeCameraStyle::Pov
    };
    let recommended_intents = StoryCameraIntent::ALL
        .into_iter()
        .filter(|intent| intent.supports(recommended_style))
        .collect::<Vec<_>>();
    let selected_indices = evenly_spaced_indices(spatial_frame_count, MAXIMUM_CINEMATIC_SAMPLES);
    let positioned = selected_indices
        .into_iter()
        .filter_map(|index| {
            let frame = eligible.get(index)?;
            let player = frame
                .players
                .iter()
                .find(|player| player.steam_id == highlight.player_id)?;
            let opponent = frame
                .players
                .iter()
                .filter(|candidate| {
                    candidate.alive
                        && candidate.steam_id != player.steam_id
                        && candidate.team != player.team
                })
                .min_by(|left, right| {
                    horizontal_distance(player.position, left.position)
                        .total_cmp(&horizontal_distance(player.position, right.position))
                });
            Some(json!({
                "tick": frame.tick,
                "kind": "player_sample",
                "actor": player.steam_id,
                "position": player.position,
                "yaw": player.yaw,
                "alive": player.alive,
                "nearestOpponentPosition": opponent.map(|value| value.position),
                "nearestOpponentId": opponent.map(|value| value.steam_id.as_str()),
                "nearestOpponentDistanceUnits": opponent.map(|value| horizontal_distance(player.position, value.position)),
            }))
        })
        .collect::<Vec<_>>();
    let verified_engagements = highlight
        .engagements
        .iter()
        .filter_map(|engagement| {
            let frame = artifact
                .frames
                .iter()
                .min_by_key(|frame| frame.tick.abs_diff(engagement.tick))?;
            let player = frame
                .players
                .iter()
                .find(|player| player.steam_id == highlight.player_id)?;
            let axis = [
                engagement.target_position[0] - player.position[0],
                engagement.target_position[1] - player.position[1],
                engagement.target_position[2] - player.position[2],
            ];
            Some(json!({
                "tick": engagement.tick,
                "target": engagement.target_id,
                "playerPosition": player.position,
                "targetPosition": engagement.target_position,
                "axis": axis,
                "distanceUnits": horizontal_distance(player.position, engagement.target_position),
            }))
        })
        .collect::<Vec<_>>();
    json!({
        "highlightId": highlight.id,
        "positionedAction": positioned,
        "verifiedEngagements": verified_engagements,
        "cameraFeasibility": {
            "highlightSpatialFrameCount": spatial_frame_count,
            "minimumSpatialSamples": 4,
            "nonPovSupportedWithoutWiderHandles": spatial_frame_count >= 4,
            "recommendedCameraStyle": recommended_style,
            "recommendedCameraIntents": recommended_intents,
            "roundStartTick": artifact.metadata.start_tick,
            "roundEndTick": artifact.metadata.end_tick,
        },
        "fidelity": {
            "source": "selected_round_replay",
            "round": artifact.metadata.round,
            "artifactStartTick": artifact.metadata.start_tick,
            "artifactEndTick": artifact.metadata.end_tick,
            "requestedStartTick": highlight.start_tick,
            "requestedEndTick": highlight.end_tick,
            "effectiveStartTick": start_tick,
            "effectiveEndTick": end_tick,
            "sampleIntervalTicks": artifact.metadata.sample_interval_ticks,
            "acceptedTickCount": artifact.metadata.accepted_tick_count,
            "targetFrameCount": eligible.len(),
            "returnedSampleCount": positioned.len(),
            "clampedToArtifactEnd": highlight.end_tick > artifact.metadata.end_tick,
        }
    })
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
pub(crate) fn seconds_to_replay_ticks(seconds: f64, tick_rate: f64) -> Result<u64, String> {
    let ticks = seconds * tick_rate;
    if !ticks.is_finite() || ticks < 0.0 || ticks > u64::MAX as f64 {
        return Err("capture handles are outside the supported tick range".to_owned());
    }
    Ok(ticks.ceil() as u64)
}

fn canonical_highlight_id(demo_id: Uuid, highlight_id: &str) -> String {
    highlight_id
        .strip_prefix(&format!("{demo_id}:"))
        .unwrap_or(highlight_id)
        .to_owned()
}

fn json_position(value: &Value) -> Option<[f64; 3]> {
    let values = value.as_array()?;
    Some([
        values.first()?.as_f64()?,
        values.get(1)?.as_f64()?,
        values.get(2)?.as_f64()?,
    ])
}

fn evenly_spaced_indices(length: usize, maximum: usize) -> Vec<usize> {
    if length <= maximum {
        return (0..length).collect();
    }
    (0..maximum)
        .map(|index| index * (length - 1) / (maximum - 1))
        .collect()
}

fn horizontal_distance(left: [f64; 3], right: [f64; 3]) -> f64 {
    (right[0] - left[0]).hypot(right[1] - left[1])
}

#[derive(Debug, Clone)]
pub(crate) struct AgentBridge {
    storage: vibe_cs_storage::Storage,
    dispatcher: DesktopBridge,
    chat_gate: Arc<Semaphore>,
    session_locks: Arc<Mutex<HashMap<Uuid, Weak<Mutex<()>>>>>,
    cancellations: Arc<Mutex<HashMap<Uuid, Arc<Cancellation>>>>,
}

impl AgentBridge {
    pub(crate) fn new(storage: vibe_cs_storage::Storage, dispatcher: DesktopBridge) -> Self {
        Self {
            storage,
            dispatcher,
            chat_gate: Arc::new(Semaphore::new(2)),
            session_locks: Arc::new(Mutex::new(HashMap::new())),
            cancellations: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn session_lock(&self, session_id: Uuid) -> Arc<Mutex<()>> {
        let mut locks = self.session_locks.lock().await;
        if let Some(lock) = locks.get(&session_id).and_then(Weak::upgrade) {
            return lock;
        }
        if locks.len() >= 256 {
            locks.retain(|_, lock| lock.strong_count() > 0);
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(session_id, Arc::downgrade(&lock));
        lock
    }
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "DesktopAgentStatus")]
pub(crate) struct AgentStatus {
    runtime_available: bool,
    configured: bool,
    provider: String,
    model: String,
    streaming: bool,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export, rename = "DesktopAgentToolCallStarted")]
pub(crate) struct AgentToolCallStarted {
    id: String,
    name: String,
    input: Value,
}

#[derive(Debug, Clone, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export, rename = "DesktopAgentChatInput")]
pub(crate) struct AgentChatInput {
    request_id: Uuid,
    session_id: Uuid,
    project_id: Uuid,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    retry_of: Option<Uuid>,
    workspace_context: AgentWorkspaceContext,
    message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export, rename = "DesktopAgentWorkspaceContext")]
pub(crate) struct AgentWorkspaceContext {
    pub(crate) project_id: Uuid,
    pub(crate) lens: AgentEditingLens,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) selected_clip_id: Option<Uuid>,
    pub(crate) selected_clip_ids: Vec<Uuid>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) target_track_id: Option<Uuid>,
    pub(crate) target_track_ids: Vec<Uuid>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) playhead_seconds: Option<f64>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) range_in_seconds: Option<f64>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(crate) range_out_seconds: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename = "DesktopAgentEditingLens")]
pub(crate) enum AgentEditingLens {
    Quick,
    Multitrack,
}

fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "type"
)]
#[ts(export, rename = "DesktopAgentEvent")]
pub(crate) enum AgentEvent {
    Started { session_id: Uuid },
    TextDelta { delta: String },
    ToolCallStarted { tool_call: AgentToolCallStarted },
    ToolCallFinished { tool_call: DomainAgentToolCall },
    Complete { turn: AgentSessionEntry },
}

fn domain_tool_call(value: vibe_cs_agent::CapturedToolCall) -> DomainAgentToolCall {
    DomainAgentToolCall {
        id: value.id,
        name: value.name,
        input: value.input,
        output: value.output,
        status: match value.status {
            vibe_cs_agent::CapturedToolCallStatus::Completed => AgentToolCallStatus::Completed,
            vibe_cs_agent::CapturedToolCallStatus::Failed => AgentToolCallStatus::Failed,
            vibe_cs_agent::CapturedToolCallStatus::AwaitingConfirmation => {
                AgentToolCallStatus::AwaitingConfirmation
            }
        },
    }
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "DesktopAgentChatResult")]
pub(crate) struct AgentChatResult {
    session_id: Uuid,
    turn: AgentSessionEntry,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "DesktopAgentCommandError")]
pub(crate) struct AgentCommandError {
    status: u16,
    code: String,
    message: String,
}

impl AgentCommandError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "invalid_agent_request".to_owned(),
            message: message.into(),
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: 503,
            code: "agent_unavailable".to_owned(),
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: 500,
            code: "agent_failed".to_owned(),
            message: message.into(),
        }
    }
}

#[tauri::command]
pub(crate) async fn agent_status(
    state: State<'_, AgentBridge>,
) -> Result<AgentStatus, AgentCommandError> {
    status(&state).await
}

async fn status(state: &AgentBridge) -> Result<AgentStatus, AgentCommandError> {
    let (config, api_key) = resolved_agent_config(state).await?;
    Ok(AgentStatus {
        runtime_available: true,
        configured: !api_key.is_empty()
            && !config.llm.model.is_empty()
            && !config.llm.base_url.is_empty(),
        provider: config.llm.provider,
        model: config.llm.model,
        streaming: true,
    })
}

async fn resolved_agent_config(
    state: &AgentBridge,
) -> Result<(vibe_cs_domain::AppConfig, String), AgentCommandError> {
    let config = state
        .storage
        .get_config()
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to read agent configuration: {error}"))
        })?
        .unwrap_or_default();
    #[cfg(all(debug_assertions, not(test)))]
    let mut config = config;
    #[cfg(all(debug_assertions, not(test)))]
    let development_key = std::env::var("VIBE_CS_AGENT_API_KEY")
        .ok()
        .filter(|value| !value.trim().is_empty());
    #[cfg(all(debug_assertions, not(test)))]
    if development_key.is_some() {
        "kimi-for-coding".clone_into(&mut config.llm.provider);
        "k3".clone_into(&mut config.llm.model);
        "https://api.kimi.com/coding/v1".clone_into(&mut config.llm.base_url);
    }
    #[cfg(all(debug_assertions, not(test)))]
    let api_key = development_key.unwrap_or_else(|| config.llm.api_key.clone());
    #[cfg(any(not(debug_assertions), test))]
    let api_key = config.llm.api_key.clone();
    Ok((config, api_key))
}

#[tauri::command]
pub(crate) async fn agent_chat(
    state: State<'_, AgentBridge>,
    input: AgentChatInput,
    on_event: Channel<AgentEvent>,
) -> Result<AgentChatResult, AgentCommandError> {
    chat(&state, input, on_event).await
}

async fn chat(
    state: &AgentBridge,
    input: AgentChatInput,
    on_event: Channel<AgentEvent>,
) -> Result<AgentChatResult, AgentCommandError> {
    let message = input.message.trim();
    if message.is_empty() || message.chars().count() > 8_000 {
        return Err(AgentCommandError::invalid(
            "agent message must contain between 1 and 8000 characters",
        ));
    }
    validate_workspace_context(&input)?;
    let cancellation = Arc::new(Cancellation::new());
    {
        let mut cancellations = state.cancellations.lock().await;
        if cancellations.contains_key(&input.request_id) {
            return Err(AgentCommandError::invalid(
                "agent request identifier is already active",
            ));
        }
        cancellations.insert(input.request_id, Arc::clone(&cancellation));
    }
    let _waiter = CancelAgentOnDrop(Arc::clone(&cancellation));
    let owned_state = state.clone();
    // The supervisor outlives a dropped IPC waiter. It always owns terminal persistence.
    tokio::spawn(async move {
        let stream = Arc::new(AgentTurnStream::new(on_event, Arc::clone(&cancellation)));
        let result = run_owned_agent_chat(&owned_state, input.clone(), Arc::clone(&stream)).await;
        stream.stop_heartbeat();
        owned_state
            .cancellations
            .lock()
            .await
            .remove(&input.request_id);
        result
    })
    .await
    .map_err(|error| AgentCommandError::internal(format!("Agent supervisor failed: {error}")))?
}

struct CancelAgentOnDrop(Arc<Cancellation>);

impl Drop for CancelAgentOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Default)]
struct AgentTurnProgress {
    content: String,
    pending_text: String,
    tool_calls: Vec<DomainAgentToolCall>,
    omitted_tools: usize,
    text_truncated: bool,
}

struct AgentTurnStream {
    channel: Channel<AgentEvent>,
    cancellation: Arc<Cancellation>,
    progress: std::sync::Mutex<AgentTurnProgress>,
    heartbeat: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl AgentTurnStream {
    fn new(channel: Channel<AgentEvent>, cancellation: Arc<Cancellation>) -> Self {
        Self {
            channel,
            cancellation,
            progress: std::sync::Mutex::new(AgentTurnProgress::default()),
            heartbeat: std::sync::Mutex::new(None),
        }
    }

    fn send(&self, event: AgentEvent) {
        let event = {
            let mut progress = self.progress.lock().expect("Agent projection lock");
            match event {
                AgentEvent::TextDelta { delta } => {
                    let remaining = AGENT_SESSION_MAX_CONTENT_CHARS
                        .saturating_sub(progress.content.chars().count());
                    progress.text_truncated |= delta.chars().count() > remaining;
                    progress.content.extend(delta.chars().take(remaining));
                    progress.pending_text.push_str(&delta);
                    if progress.pending_text.len() < TEXT_DELTA_BATCH_BYTES {
                        return;
                    }
                    AgentEvent::TextDelta {
                        delta: std::mem::take(&mut progress.pending_text),
                    }
                }
                AgentEvent::ToolCallFinished { ref tool_call } => {
                    if progress.tool_calls.len() == AGENT_SESSION_MAX_TOOL_CALLS {
                        progress.tool_calls.remove(0);
                        progress.omitted_tools += 1;
                    }
                    progress.tool_calls.push(tool_call.clone());
                    event
                }
                _ => event,
            }
        };
        if self.channel.send(event).is_err() {
            self.cancellation.cancel();
        }
    }

    fn flush(&self) {
        let delta = std::mem::take(
            &mut self
                .progress
                .lock()
                .expect("Agent projection lock")
                .pending_text,
        );
        if !delta.is_empty() && self.channel.send(AgentEvent::TextDelta { delta }).is_err() {
            self.cancellation.cancel();
        }
    }

    fn stop_heartbeat(&self) {
        if let Some(task) = self.heartbeat.lock().expect("Agent heartbeat lock").take() {
            task.abort();
        }
    }
}

impl Drop for AgentTurnStream {
    fn drop(&mut self) {
        self.stop_heartbeat();
    }
}

async fn run_owned_agent_chat(
    state: &AgentBridge,
    input: AgentChatInput,
    stream: Arc<AgentTurnStream>,
) -> Result<AgentChatResult, AgentCommandError> {
    let turn = state
        .storage
        .begin_agent_turn(
            input.session_id,
            input.request_id,
            input.message.clone(),
            input.retry_of,
        )
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to start durable Agent turn: {error}"))
        })?;
    stream.send(AgentEvent::Started {
        session_id: input.session_id,
    });
    let runner_state = state.clone();
    let runner_input = input.clone();
    let runner_stream = Arc::clone(&stream);
    let session_lock = state.session_lock(input.session_id).await;
    let session_guard = tokio::select! {
        guard = session_lock.lock() => Some(guard),
        () = stream.cancellation.cancelled() => None,
    };
    let result = if session_guard.is_some() {
        tokio::spawn(async move {
            run_scheduled_agent_chat(
                &runner_state,
                &runner_input,
                &runner_stream,
                runner_input.session_id,
                &runner_stream.cancellation,
            )
            .await
        })
        .await
        .unwrap_or_else(|error| {
            Err(AgentCommandError::internal(format!(
                "Agent runner failed: {error}"
            )))
        })
    } else {
        Err(AgentCommandError::unavailable(
            "agent request was cancelled",
        ))
    };
    stream.flush();
    let cancelled = stream.cancellation.is_cancelled();
    let update = {
        let progress = stream.progress.lock().expect("Agent projection lock");
        let mut content = progress.content.clone();
        let mut notices = Vec::new();
        if progress.omitted_tools > 0 {
            notices.push(format!(
                "{} earlier tool results omitted",
                progress.omitted_tools
            ));
        }
        if progress.text_truncated {
            notices.push("reply text abbreviated".to_owned());
        }
        if !notices.is_empty() {
            let notice = format!("\n[Bounded turn record: {}.]", notices.join("; "));
            content = content
                .chars()
                .take(AGENT_SESSION_MAX_CONTENT_CHARS - notice.chars().count())
                .collect();
            content.push_str(&notice);
        }
        AgentTurnUpdate {
            expected_status: AgentTurnStatus::Streaming,
            status: if cancelled {
                AgentTurnStatus::Cancelled
            } else if result.is_ok() {
                AgentTurnStatus::Completed
            } else {
                AgentTurnStatus::Failed
            },
            content,
            tool_calls: progress.tool_calls.clone(),
            error: if cancelled {
                None
            } else {
                result.as_ref().err().map(|error| error.message.clone())
            },
            metadata: result.ok().map(Box::new),
        }
    };
    let mut retry_delay = Duration::from_millis(25);
    let terminal = loop {
        match state
            .storage
            .finish_agent_turn(
                input.session_id,
                input.request_id,
                turn.id(),
                update.clone(),
            )
            .await
        {
            Ok(Some(turn)) => break turn,
            Ok(None) => {
                return Err(AgentCommandError::internal(
                    "Agent session disappeared before its turn finished",
                ));
            }
            Err(error) if error.is_transient() => {
                tokio::time::sleep(retry_delay).await;
                retry_delay = (retry_delay * 2).min(Duration::from_secs(1));
            }
            Err(error) => {
                if let Err(cleanup) = state
                    .storage
                    .release_agent_turn_lease(input.session_id, input.request_id)
                    .await
                {
                    tracing::error!(%cleanup, "unable to release failed Agent turn lease");
                }
                return Err(AgentCommandError::internal(format!(
                    "unable to save terminal Agent turn: {error}"
                )));
            }
        }
    };
    stream.stop_heartbeat();
    stream.send(AgentEvent::Complete {
        turn: terminal.clone(),
    });
    Ok(AgentChatResult {
        session_id: input.session_id,
        turn: terminal,
    })
}

fn validate_workspace_context(input: &AgentChatInput) -> Result<(), AgentCommandError> {
    if input.workspace_context.project_id != input.project_id {
        return Err(AgentCommandError::invalid(
            "agent workspace context targets another Project",
        ));
    }
    let context = &input.workspace_context;
    if [
        context.playhead_seconds,
        context.range_in_seconds,
        context.range_out_seconds,
    ]
    .into_iter()
    .flatten()
    .any(|seconds| !seconds.is_finite() || seconds < 0.0)
    {
        return Err(AgentCommandError::invalid(
            "workspace playhead and In/Out positions must be finite, non-negative seconds",
        ));
    }
    Ok(())
}

async fn run_scheduled_agent_chat(
    state: &AgentBridge,
    input: &AgentChatInput,
    on_event: &AgentTurnStream,
    session_id: Uuid,
    cancellation: &Cancellation,
) -> Result<AgentTurnMetadata, AgentCommandError> {
    let _chat_permit = tokio::select! {
        permit = state.chat_gate.acquire() => permit
            .map_err(|_| AgentCommandError::unavailable("agent scheduler is closed"))?,
        () = cancellation.cancelled() => return Err(AgentCommandError::unavailable("agent request was cancelled")),
    };
    run_agent_chat(state, input, on_event, session_id, cancellation).await
}

#[tauri::command]
pub(crate) async fn agent_cancel(
    state: State<'_, AgentBridge>,
    request_id: Uuid,
) -> Result<bool, AgentCommandError> {
    let cancellation = state.cancellations.lock().await.get(&request_id).cloned();
    if let Some(cancellation) = cancellation {
        cancellation.cancel();
        return Ok(true);
    }
    Ok(false)
}

async fn run_agent_chat(
    state: &AgentBridge,
    input: &AgentChatInput,
    on_event: &AgentTurnStream,
    session_id: Uuid,
    cancellation: &Cancellation,
) -> Result<AgentTurnMetadata, AgentCommandError> {
    let message = input.message.trim();
    let session = state
        .storage
        .get_agent_session(session_id)
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to read durable Agent session: {error}"))
        })?
        .ok_or_else(|| AgentCommandError::invalid("Agent session does not exist"))?;
    let history = model_history(&session, input.request_id).map_err(AgentCommandError::invalid)?;
    let history_bytes = history
        .iter()
        .map(|message| message.role.len() + message.content.len())
        .sum::<usize>();
    let (config, api_key) = resolved_agent_config(state).await?;
    if api_key.is_empty() || config.llm.model.is_empty() || config.llm.base_url.is_empty() {
        return Err(AgentCommandError::unavailable(
            "configure an AI provider in Vibe CS settings first",
        ));
    }
    let project = state
        .storage
        .get_project(input.project_id)
        .await
        .map_err(|error| AgentCommandError::internal(format!("unable to read Project: {error}")))?
        .ok_or_else(|| AgentCommandError::invalid("Project does not exist"))?;
    let requested_demo_ids = project_demo_ids(&project);
    let mut series = Vec::with_capacity(requested_demo_ids.len());
    for id in requested_demo_ids.iter().copied() {
        let demo = serde_json::to_value(state.storage.get_demo(id).await.map_err(|error| {
            AgentCommandError::internal(format!("unable to read demo evidence: {error}"))
        })?)
        .map_err(|error| AgentCommandError::internal(error.to_string()))?;
        let analysis = state.storage.get_analysis(id).await.map_err(|error| {
            AgentCommandError::internal(format!("unable to read demo analysis: {error}"))
        })?;
        let analysis = analysis
            .as_ref()
            .map(demo_evidence_with_capture_bounds)
            .transpose()
            .map_err(|error| AgentCommandError::internal(error.to_string()))?
            .unwrap_or(Value::Null);
        series.push((id, demo, analysis));
    }
    let raw_analysis = series.first().map_or(Value::Null, |entry| entry.2.clone());
    let evidence = if series.len() > 1 {
        series_evidence_analysis(&series)
    } else {
        raw_analysis.clone()
    };
    let cinematic = series
        .iter()
        .map(|(demo_id, _, analysis)| {
            CinematicReplayHost::new(
                state.storage.clone(),
                state.dispatcher.clone(),
                *demo_id,
                analysis,
                series.len() > 1,
            )
        })
        .collect();
    let mut workspace = serde_json::to_value(&input.workspace_context)
        .map_err(|error| AgentCommandError::internal(error.to_string()))?;
    if let Some(object) = workspace.as_object_mut() {
        object.insert(
            "resources".to_owned(),
            json!({
                "demoIds": requested_demo_ids,
                "projectId": project.id,
                "projectRevision": project.revision,
            }),
        );
    }
    let tool_host = Arc::new(DesktopAgentToolHost {
        cinematic,
        evidence,
        workspace: workspace.clone(),
        bridge: state.clone(),
        project_id: project.id,
        session_id,
        turn_id: input.request_id,
    }) as Arc<dyn AgentToolHost>;
    let provider = config.llm.provider.clone();
    let model = config.llm.model.clone();
    let context = turn_context(&workspace, &project);
    let context_bytes = serde_json::to_vec(&json!({
        "workspace": workspace,
        "project": context.project,
    }))
    .map_err(|error| AgentCommandError::internal(error.to_string()))?
    .len();
    tracing::info!(
        request_id = %input.request_id,
        project_id = %project.id,
        host_context_bytes = context_bytes,
        model_history_messages = history.len(),
        model_history_bytes = history_bytes,
        "Agent context assembled"
    );
    let lease = ProjectEditLease {
        id: Uuid::new_v4(),
        project_id: project.id,
        session_id,
        turn_id: input.request_id,
        base_revision: project.revision,
        acquired_at: Utc::now(),
        heartbeat_at: Utc::now(),
    };
    let lease = match state
        .storage
        .acquire_project_edit_lease(lease)
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to acquire Project edit lease: {error}"))
        })? {
        ProjectLeaseAcquire::Acquired(lease) => lease,
        ProjectLeaseAcquire::Held(lease) => {
            return Err(AgentCommandError::unavailable(format!(
                "Project is already being edited by Agent turn {}",
                lease.turn_id
            )));
        }
    };
    let heartbeat_storage = state.storage.clone();
    let heartbeat_project_id = project.id;
    let heartbeat_lease_id = lease.id;
    let heartbeat_cancellation = Arc::clone(&on_event.cancellation);
    let lease_heartbeat = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        interval.tick().await;
        loop {
            interval.tick().await;
            if !matches!(
                heartbeat_storage
                    .heartbeat_project_edit_lease(heartbeat_project_id, heartbeat_lease_id)
                    .await,
                Ok(true)
            ) {
                heartbeat_cancellation.cancel();
                break;
            }
        }
    });
    *on_event.heartbeat.lock().expect("Agent heartbeat lock") = Some(lease_heartbeat);
    let request = EmbeddedAgentRequest {
        request_id: input.request_id.to_string(),
        message: message.to_owned(),
        history,
        config: EmbeddedAgentConfig {
            provider: config.llm.provider,
            model: config.llm.model,
            base_url: config.llm.base_url,
            api_key,
            provider_protocol: match config.llm.parameter_style {
                LlmParameterStyle::OpenAi => EmbeddedAgentProviderProtocol::OpenAi,
                LlmParameterStyle::Anthropic => EmbeddedAgentProviderProtocol::Anthropic,
            },
            custom_instructions: config.llm.prompt,
            provider_parameters: config.llm.parameters,
        },
        context,
        tool_host,
    };
    let response = vibe_cs_agent::run_agent(request, cancellation, |event| match event {
        EmbeddedAgentStreamEvent::TextDelta(delta) => {
            on_event.send(AgentEvent::TextDelta { delta });
        }
        EmbeddedAgentStreamEvent::ToolCallStarted { id, name, input } => {
            on_event.send(AgentEvent::ToolCallStarted {
                tool_call: AgentToolCallStarted { id, name, input },
            });
        }
        EmbeddedAgentStreamEvent::ToolCallFinished(tool_call) => {
            on_event.send(AgentEvent::ToolCallFinished {
                tool_call: domain_tool_call(tool_call),
            });
        }
    })
    .await
    .map_err(|error| match error {
        vibe_cs_agent::AgentError::Invalid(message) => AgentCommandError::invalid(message),
        vibe_cs_agent::AgentError::Cancelled => AgentCommandError::unavailable(error.to_string()),
        vibe_cs_agent::AgentError::Provider(message) => AgentCommandError::unavailable(message),
        vibe_cs_agent::AgentError::Stalled { timeout_seconds } => AgentCommandError::unavailable(
            format!("Agent 在 {timeout_seconds} 秒内没有产生新进展。"),
        ),
    });
    let usage = response?.usage;
    Ok(AgentTurnMetadata {
        provider,
        model,
        input_tokens: usage.map(|item| item.input_tokens),
        output_tokens: usage.map(|item| item.output_tokens),
        total_tokens: usage.map(|item| item.total_tokens),
        cached_input_tokens: usage.map(|item| item.cached_input_tokens),
        reasoning_tokens: usage.map(|item| item.reasoning_tokens),
        // No provider pricing table is configured. Unknown is honest; zero
        // would claim the call was free.
        estimated_cost_usd: None,
    })
}

fn project_demo_ids(project: &vibe_cs_domain::Project) -> Vec<Uuid> {
    let mut requested = project.document.settings.source_demo_ids.clone();
    requested.extend(
        project
            .document
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .filter_map(|clip| {
                clip.capture_intent
                    .as_ref()
                    .map(|intent| intent.demo_id)
                    .or_else(|| {
                        clip.metadata
                            .get("demo_id")
                            .and_then(Value::as_str)
                            .and_then(|value| Uuid::parse_str(value).ok())
                    })
            }),
    );
    requested.sort_unstable();
    requested.dedup();
    requested.truncate(vibe_cs_domain::MAX_PROJECT_SOURCE_DEMOS);
    requested
}

fn series_evidence_analysis(series: &[(Uuid, Value, Value)]) -> Value {
    let mut highlights = Vec::new();
    let mut players = BTreeMap::<String, Value>::new();
    for (demo_id, _demo, analysis) in series {
        let map_name = analysis.get("map_name").cloned().unwrap_or(Value::Null);
        let tick_rate = analysis.get("tick_rate").cloned().unwrap_or(Value::Null);
        for player in analysis
            .get("players")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(32)
        {
            if let Some(id) = player.get("steam_id").and_then(Value::as_str) {
                players
                    .entry(id.to_owned())
                    .or_insert_with(|| player.clone());
            }
        }
        let selected_highlights = analysis
            .get("highlights")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for highlight in &selected_highlights {
            let Some(source_id) = highlight.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut item = highlight.as_object().cloned().unwrap_or_default();
            item.insert("id".to_owned(), json!(format!("{demo_id}:{source_id}")));
            item.insert("source_highlight_id".to_owned(), json!(source_id));
            item.insert("demo_id".to_owned(), json!(demo_id));
            item.insert("map_name".to_owned(), map_name.clone());
            item.insert("tick_rate".to_owned(), tick_rate.clone());
            highlights.push(Value::Object(item));
        }
    }
    json!({
        "demo_id": null,
        "map_name": null,
        "tick_rate": 64.0,
        "duration_seconds": null,
        "teams": [],
        "players": players.into_values().collect::<Vec<_>>(),
        "rounds": [],
        "highlights": highlights,
        "insights": {"round_economy":[],"matchups":[],"availability":null},
        "series_demo_count": series.len(),
    })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn host_preparation_failure_persists_turn_without_renderer_writes() {
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        let session = storage
            .create_agent_session("Host lifecycle".to_owned())
            .await
            .unwrap();
        let state = AgentBridge::new(
            storage.clone(),
            DesktopBridge::new(Arc::new(tokio::sync::OnceCell::new())),
        );
        let project_id = Uuid::new_v4();
        let input = serde_json::from_value(json!({
            "requestId":Uuid::new_v4(),"sessionId":session.id,"projectId":project_id,
            "message":"Keep my instruction", "retryOf":null, "workspaceContext":{
                "projectId":project_id,"lens":"quick","selectedClipId":null,"selectedClipIds":[],
                "targetTrackId":null,"targetTrackIds":[],"playheadSeconds":null,"rangeInSeconds":null,"rangeOutSeconds":null
            }
        })).unwrap();
        let _ = chat(&state, input, Channel::new(|_| Ok(()))).await;
        let persisted = storage
            .get_agent_session(session.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            persisted.entries.len(),
            2,
            "the host must own the durable request and terminal reply"
        );
        assert!(matches!(
            &persisted.entries[1],
            vibe_cs_domain::AgentSessionEntry::Assistant {
                status: Some(vibe_cs_domain::AgentTurnStatus::Failed),
                error: Some(_),
                ..
            }
        ));
    }

    async fn lifecycle_fixture(
        outcome: &'static str,
    ) -> (AgentBridge, AgentChatInput, tokio::task::JoinHandle<()>) {
        use axum::{Router, response::IntoResponse, routing::post};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let counter = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let counter = Arc::clone(&counter);
                async move {
                    let index = counter.fetch_add(1, Ordering::SeqCst);
                    if index > 0 && outcome == "stall" {
                        std::future::pending::<()>().await;
                    }
                    if index > 0 && outcome == "fail" {
                        return (axum::http::StatusCode::BAD_GATEWAY, "test provider failed").into_response();
                    }
                    let (delta, finish) = if index == 0 {
                        (json!({"role":"assistant","tool_calls":[{"index":0,"id":"read-current","type":"function","function":{"name":"read_workspace","arguments":"{}"}}]}), "tool_calls")
                    } else {
                        (json!({"role":"assistant","content":"The workspace is current."}), "stop")
                    };
                    let chunk = |delta: Value, finish: Option<&str>| json!({"id":"host-test","object":"chat.completion.chunk","created":0,"model":"host-test","choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
                    let body = format!("data: {}\n\ndata: {}\n\ndata: [DONE]\n\n", chunk(delta, None), chunk(json!({}), Some(finish)));
                    ([("content-type", "text/event-stream")], body).into_response()
                }
            }),
        );
        let provider = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        let mut config = vibe_cs_domain::AppConfig::default();
        config.llm.api_key = "host-test-key".to_owned();
        config.llm.base_url = format!("http://{address}/v1");
        config.llm.model = "host-test".to_owned();
        config.llm.provider = "host-test".to_owned();
        config.llm.parameter_style = LlmParameterStyle::OpenAi;
        storage.put_config(config).await.unwrap();
        let project_id = Uuid::new_v4();
        let story_id = Uuid::new_v4();
        let project: vibe_cs_domain::Project = serde_json::from_value(json!({
            "id":project_id,"name":"Host turn","revision":1,"created_at":Utc::now(),"updated_at":Utc::now(),
            "document":{"width":1920,"height":1080,"fps":60,"duration_seconds":0,"story_track_id":story_id,
                "tracks":[{"id":story_id,"name":"Story","kind":"video","order":0,"muted":false,"solo":false,"volume":1,"pan":0,"keyframes":[],"locked":false,"hidden":false,"clips":[]}],
                "markers":[],"settings":{"source_demo_ids":[],"ripple_sequence_markers":false,"use_media_proxies":false}}
        })).unwrap();
        storage.create_project(project).await.unwrap();
        let session = storage
            .create_agent_session("Host lifecycle".to_owned())
            .await
            .unwrap();
        let input = serde_json::from_value(json!({
            "requestId":Uuid::new_v4(),"sessionId":session.id,"projectId":project_id,"retryOf":null,
            "message":"Read the workspace and finish", "workspaceContext":{
                "projectId":project_id,"lens":"quick","selectedClipId":null,"selectedClipIds":[],
                "targetTrackId":null,"targetTrackIds":[],"playheadSeconds":null,"rangeInSeconds":null,"rangeOutSeconds":null
            }
        })).unwrap();
        (
            AgentBridge::new(
                storage,
                DesktopBridge::new(Arc::new(tokio::sync::OnceCell::new())),
            ),
            input,
            provider,
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn host_model_tool_turn_is_durable_before_complete_and_releases_lease() {
        let (state, input, provider) = lifecycle_fixture("complete").await;
        let project_id = input.project_id;
        let completed = Arc::new(std::sync::Mutex::new(None));
        let observed = Arc::clone(&completed);
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            chat(
                &state,
                input,
                Channel::new(move |body| {
                    let event: Value = body.deserialize().unwrap();
                    if event["type"] == "complete" {
                        *observed.lock().unwrap() = Some(event["turn"].clone());
                    }
                    Ok(())
                }),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        provider.abort();
        let persisted = state
            .storage
            .get_agent_session(result.session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(persisted.entries.last(), Some(&result.turn));
        assert_eq!(
            completed.lock().unwrap().as_ref(),
            Some(&serde_json::to_value(&result.turn).unwrap())
        );
        assert!(
            matches!(&result.turn,AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Completed),tool_calls,content,..} if tool_calls.len()==1 && content=="The workspace is current.")
        );
        assert!(
            state
                .storage
                .get_project_edit_lease(project_id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(state.cancellations.lock().await.len(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropped_ipc_waiter_cancels_host_and_persists_completed_tool_evidence() {
        let (state, input, provider) = lifecycle_fixture("stall").await;
        let project_id = input.project_id;
        let session_id = input.session_id;
        let tool_finished = Arc::new(tokio::sync::Notify::new());
        let observed = Arc::clone(&tool_finished);
        let runner = state.clone();
        let waiter = tokio::spawn(async move {
            chat(
                &runner,
                input,
                Channel::new(move |body| {
                    let event: Value = body.deserialize().unwrap();
                    if event["type"] == "toolCallFinished" {
                        observed.notify_one();
                    }
                    Ok(())
                }),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(5), tool_finished.notified())
            .await
            .unwrap();
        assert!(
            state
                .storage
                .get_project_edit_lease(project_id)
                .await
                .unwrap()
                .is_some()
        );
        waiter.abort();
        tokio::time::timeout(Duration::from_secs(5),async {
            loop {
                let session = state.storage.get_agent_session(session_id).await.unwrap().unwrap();
                if matches!(session.entries.last(),Some(AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Cancelled),tool_calls,..}) if tool_calls.len()==1) { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        provider.abort();
        assert!(
            state
                .storage
                .get_project_edit_lease(project_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn disconnected_channel_cancels_the_host_turn_without_losing_its_tools() {
        let (state, input, provider) = lifecycle_fixture("stall").await;
        let project_id = input.project_id;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            chat(
                &state,
                input,
                Channel::new(move |body| {
                    let event: Value = body.deserialize().unwrap();
                    if event["type"] == "toolCallFinished" {
                        return Err(std::io::Error::other("test disconnected renderer").into());
                    }
                    Ok(())
                }),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        provider.abort();
        assert!(
            matches!(&result.turn,AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Cancelled),tool_calls,..} if tool_calls.len()==1)
        );
        assert!(
            state
                .storage
                .get_project_edit_lease(project_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn provider_failure_keeps_completed_tools_and_terminalizes_the_same_host_turn() {
        let (state, input, provider) = lifecycle_fixture("fail").await;
        let project_id = input.project_id;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            chat(&state, input, Channel::new(|_| Ok(()))),
        )
        .await
        .unwrap()
        .unwrap();
        provider.abort();
        assert!(
            matches!(&result.turn,AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Failed),error:Some(_),tool_calls,..} if tool_calls.len()==1)
        );
        assert!(
            state
                .storage
                .get_project_edit_lease(project_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn runner_panic_is_terminalized_by_the_host_supervisor() {
        let (state, input, provider) = lifecycle_fixture("complete").await;
        let project_id = input.project_id;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            chat(
                &state,
                input,
                Channel::new(|body| {
                    let event: Value = body.deserialize().unwrap();
                    assert_ne!(event["type"], "toolCallStarted", "test runner interruption");
                    Ok(())
                }),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        provider.abort();
        assert!(matches!(
            &result.turn,
            AgentSessionEntry::Assistant {
                status: Some(AgentTurnStatus::Failed),
                error: Some(_),
                ..
            }
        ));
        assert!(
            state
                .storage
                .get_project_edit_lease(project_id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(state.cancellations.lock().await.len(), 0);
    }

    #[test]
    fn story_source_offset_is_explicit_and_does_not_change_timeline_duration() {
        let input: StoryClipInput = serde_json::from_value(json!({
            "name":"Winning shot", "demoId":Uuid::new_v4(), "playerId":"76561198041683378",
            "startTick":173_150, "endTick":173_950, "preRollSeconds":2.0, "postRollSeconds":0.5,
            "sourceInSeconds":0.75, "durationSeconds":14.0, "cameraStyle":"pov",
            "cameraIntent":"player_pov", "rationale":"retain the winning kill in the visible slice"
        }))
        .expect("explicit source offset");
        let clip = input.into_timeline_clip(30.0);
        assert!((clip.placement.source_in - 0.75).abs() < f64::EPSILON);
        assert!((clip.placement.source_out - 14.75).abs() < f64::EPSILON);
        assert!((clip.placement.duration - 14.0).abs() < f64::EPSILON);
        assert!((clip.placement.start - 30.0).abs() < f64::EPSILON);
    }

    #[test]
    fn used_window_coverage_excludes_an_event_exactly_at_source_out() {
        use vibe_cs_domain::{
            EventKind, Highlight, HighlightKind, MatchAnalysis, RoundSummary, TimelineEvent,
        };
        let mut input = story_input();
        input.start_tick = 173_150;
        input.end_tick = 173_950;
        input.pre_roll_seconds = 2.0;
        input.post_roll_seconds = 0.5;
        input.duration_seconds = 14.0;
        let mut clip = input.into_timeline_clip(30.0);
        clip.placement.source_in = 0.25;
        clip.placement.source_out = 14.25;
        let capture = clip.capture_intent.as_ref().unwrap();
        let analysis = MatchAnalysis {
            demo_id: capture.demo_id,
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 3000.0,
            verified_total_ticks: Some(200_000),
            teams: Vec::new(),
            players: Vec::new(),
            rounds: vec![RoundSummary {
                number: 7,
                start_tick: 170_000,
                end_tick: 173_950,
                winner: "A".to_owned(),
                reason: "elimination".to_owned(),
                team_a_score: 4,
                team_b_score: 3,
                events: vec![TimelineEvent {
                    id: "winning-kill".to_owned(),
                    tick: 173_950,
                    seconds: 0.0,
                    kind: EventKind::Kill,
                    actor: Some(capture.player_id.clone()),
                    target: Some("opponent".to_owned()),
                    weapon: None,
                    headshot: true,
                    penetrated: false,
                    position: None,
                    detail: json!({}),
                }],
            }],
            highlights: vec![Highlight {
                id: capture.highlight_id.clone().unwrap(),
                player_id: capture.player_id.clone(),
                round: 7,
                start_tick: 173_150,
                end_tick: 173_950,
                kind: HighlightKind::OneTap,
                title: "Winning kill".to_owned(),
                description: String::new(),
                score: 1.0,
                tags: Vec::new(),
                victims: Vec::new(),
            }],
        };
        let missed = crate::agent_context::clip_event_coverage(&clip, &analysis).unwrap();
        assert_eq!(missed["captureRange"]["startTick"], 173_022);
        assert_eq!(
            missed["usedRange"],
            json!({"startTick":173_038,"endTickExclusive":173_934})
        );
        assert_eq!(missed["eventCoverage"]["missingEvents"][0]["tick"], 173_950);
        clip.placement.source_in = 0.5;
        clip.placement.source_out = 14.5;
        let boundary = crate::agent_context::clip_event_coverage(&clip, &analysis).unwrap();
        assert_eq!(boundary["usedRange"]["endTickExclusive"], 173_950);
        assert_eq!(boundary["eventCoverage"]["visibleCount"], 0);
        clip.placement.source_in = 0.75;
        clip.placement.source_out = 14.75;
        let included = crate::agent_context::clip_event_coverage(&clip, &analysis).unwrap();
        assert_eq!(included["eventCoverage"]["visibleCount"], 1);
        assert_eq!(included["eventCoverage"]["status"], "complete");
        assert!((clip.placement.duration - 14.0).abs() < f64::EPSILON);
    }

    #[test]
    fn workspace_context_preserves_timeline_selection_and_validates_time_positions() {
        let project_id = uuid::Uuid::from_u128(1);
        let clip_id = uuid::Uuid::from_u128(2);
        let track_id = uuid::Uuid::from_u128(3);
        let workspace = serde_json::json!({
            "projectId": project_id, "lens":"multitrack", "selectedClipId":clip_id,
            "selectedClipIds":[clip_id], "targetTrackId":track_id, "targetTrackIds":[track_id],
            "playheadSeconds":12.5, "rangeInSeconds":10.0, "rangeOutSeconds":20.0
        });
        let input = serde_json::json!({
            "requestId":uuid::Uuid::new_v4(), "sessionId":uuid::Uuid::new_v4(),
            "projectId":project_id, "message":"Shorten this range", "retryOf":null, "workspaceContext":workspace
        });
        let parsed: super::AgentChatInput =
            serde_json::from_value(input.clone()).expect("view context");
        super::validate_workspace_context(&parsed).expect("valid view times");
        assert_eq!(
            serde_json::to_value(&parsed.workspace_context).unwrap(),
            workspace
        );
        for field in ["playheadSeconds", "rangeInSeconds", "rangeOutSeconds"] {
            let mut invalid = input.clone();
            invalid["workspaceContext"][field] = serde_json::json!(-1);
            let parsed = serde_json::from_value(invalid).expect("numeric context");
            assert!(super::validate_workspace_context(&parsed).is_err());
        }
    }

    use super::*;
    use vibe_cs_domain::{
        RoundReplayFieldAvailability, RoundReplayFields, RoundReplayFrame, RoundReplayMetadata,
        RoundReplayPlayer,
    };

    fn replay_artifact(frame_count: usize) -> RoundReplayArtifact {
        RoundReplayArtifact {
            dynamic_props: Vec::new(),
            he_detonations: Vec::new(),
            bullet_traces: Vec::new(),
            hurt_events: Vec::new(),
            death_events: Vec::new(),
            grenade_throw_events: Vec::new(),
            metadata: RoundReplayMetadata {
                producer_run_id: Uuid::from_u128(1),
                demo_id: Uuid::from_u128(2),
                input_sha256: "a".repeat(64),
                input_size: 1,
                round: 7,
                start_tick: 100,
                end_tick: 200,
                tick_rate: 64.0,
                sampling_contract_version: 1,
                sample_interval_ticks: 8,
                requested_tick_count: 101,
                accepted_tick_count: u32::try_from(frame_count).expect("bounded frames"),
                event_tick_count: 0,
                freeze_end_tick: None,
                players_per_frame: 1,
                fields: RoundReplayFields {
                    pitch: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                    position: RoundReplayFieldAvailability::Required,
                    yaw: RoundReplayFieldAvailability::Required,
                    health: RoundReplayFieldAvailability::Required,
                    armor: RoundReplayFieldAvailability::Required,
                    life_state: RoundReplayFieldAvailability::Required,
                    money: RoundReplayFieldAvailability::Required,
                    current_equipment_value: RoundReplayFieldAvailability::Required,
                    round_start_equipment_value: RoundReplayFieldAvailability::Required,
                    has_helmet: RoundReplayFieldAvailability::Required,
                    active_weapon_name: RoundReplayFieldAvailability::Nullable,
                },
            },
            frames: (0..frame_count)
                .map(|index| RoundReplayFrame {
                    projectiles: Vec::new(),
                    bomb: None,
                    weapon_fires: Vec::new(),
                    tick: 110 + u64::try_from(index).expect("bounded index") * 10,
                    players: vec![RoundReplayPlayer {
                        pitch: 0.0,
                        steam_id: "76561198041683378".to_owned(),
                        name: "NiKo".to_owned(),
                        team: "B".to_owned(),
                        side: "CT".to_owned(),
                        position: [
                            f64::from(u32::try_from(index).expect("bounded index")),
                            2.0,
                            3.0,
                        ],
                        yaw: 90.0,
                        health: 100,
                        armor: 100,
                        life_state: 0,
                        alive: true,
                        money: 1_000,
                        current_equipment_value: 4_000,
                        round_start_equipment_value: 4_000,
                        has_helmet: true,
                        active_weapon_name: Some("ak47".to_owned()),
                        motion: vibe_cs_domain::ReplayMotion::default(),
                    }],
                })
                .collect(),
        }
    }

    fn story_input() -> StoryClipInput {
        StoryClipInput {
            name: "NiKo R7".to_owned(),
            demo_id: Uuid::from_u128(10),
            highlight_id: Some("7:niko:multi".to_owned()),
            player_id: "76561198041683378".to_owned(),
            start_tick: 1_000,
            end_tick: 1_400,
            pre_roll_seconds: 2.0,
            post_roll_seconds: 2.0,
            duration_seconds: 12.0,
            source_in_seconds: 0.0,
            camera_style: HlaeCameraStyle::Pov,
            camera_intent: StoryCameraIntent::PlayerPov,
            rationale: "keep the verified action".to_owned(),
            presentation: None,
        }
    }

    #[test]
    fn agent_story_clip_preserves_complex_hlae_camera_design() {
        let mut input = story_input();
        input.camera_style = HlaeCameraStyle::Crane;
        input.camera_intent = StoryCameraIntent::RiseAfterClimax;
        input.rationale =
            "Rise above the verified final engagement after the last elimination.".to_owned();
        input.presentation = Some(StoryPresentationInput {
            camera_fov: 90.0,
            viewmodel_fov: 68.0,
            flash_alpha: 96,
            show_hud: false,
            show_radar: false,
            voice: RecordingVoicePolicy::Muted,
        });

        input
            .validate_camera_design()
            .expect("purposeful camera design");
        let clip = input.into_timeline_clip(0.0);
        let capture = clip.capture_intent.expect("Capture Intent");
        assert_eq!(capture.camera_style, HlaeCameraStyle::Crane);
        assert_eq!(
            capture
                .presentation
                .expect("per-shot presentation")
                .flash_alpha,
            96
        );
        assert_eq!(clip.metadata["camera_intent"], "rise_after_climax");
        assert!(
            clip.metadata["camera_rationale"]
                .as_str()
                .is_some_and(|value| { value.contains("final engagement") })
        );
    }

    #[test]
    fn agent_story_clip_rejects_a_camera_style_that_does_not_match_its_intent() {
        let mut input = story_input();
        input.camera_style = HlaeCameraStyle::Flyby;
        input.camera_intent = StoryCameraIntent::HoldCrossfire;

        let error = input
            .validate_camera_design()
            .expect_err("a flyby cannot hold a readable crossfire");
        assert!(error.contains("does not express its camera intent"));
        assert!(error.contains("hold_crossfire"));
        assert!(error.contains("[\"static\"]"));
    }

    #[test]
    fn whole_story_replan_reuses_a_covering_take_once_without_changing_target_timing() {
        let mut recorded = story_input()
            .into_timeline_clip(0.0)
            .with_recorded_take(Uuid::from_u128(20), Uuid::from_u128(21), 20.0)
            .expect("recorded Story Take");
        recorded.id = Uuid::from_u128(22);
        recorded.placement.volume = 0.5;
        recorded.metadata["review"] = json!("keep");
        let fingerprint = recorded
            .capture_intent
            .as_ref()
            .expect("Capture Intent")
            .fingerprint()
            .expect("fingerprint");
        let mut candidates = HashMap::from([(fingerprint, vec![recorded.clone()])]);

        let reused =
            reuse_compatible_story_take(story_input().into_timeline_clip(30.0), &mut candidates)
                .expect("compatible Take");

        assert_eq!(reused.id, recorded.id);
        assert!((reused.placement.start - 30.0).abs() < f64::EPSILON);
        assert!((reused.placement.duration - 12.0).abs() < f64::EPSILON);
        assert!((reused.placement.source_out - 12.0).abs() < f64::EPSILON);
        assert!((reused.placement.volume - 0.5).abs() < f64::EPSILON);
        assert_eq!(reused.metadata["review"], "keep");
        assert_eq!(
            reused.materialization_state().expect("material state"),
            vibe_cs_domain::TimelineClipMaterializationState::Recorded
        );

        let duplicate =
            reuse_compatible_story_take(story_input().into_timeline_clip(42.0), &mut candidates)
                .expect("duplicate Story clip");
        assert!(matches!(duplicate.material, TimelineClipMaterial::Planned));
        assert_ne!(duplicate.id, recorded.id);
    }

    #[test]
    fn story_take_reuse_skips_short_candidates_and_preserves_them_for_shorter_placements() {
        let target = story_input().into_timeline_clip(30.0);
        let short = story_input()
            .into_timeline_clip(0.0)
            .with_recorded_take(Uuid::from_u128(30), Uuid::from_u128(31), 6.0)
            .unwrap();
        let long = story_input()
            .into_timeline_clip(0.0)
            .with_recorded_take(Uuid::from_u128(40), Uuid::from_u128(41), 20.0)
            .unwrap();
        let fingerprint = target
            .capture_intent
            .as_ref()
            .unwrap()
            .fingerprint()
            .unwrap();
        let mut candidates = HashMap::from([(fingerprint.clone(), vec![short.clone()])]);
        let planned = reuse_compatible_story_take(target.clone(), &mut candidates).unwrap();
        assert_eq!(planned, target);
        candidates
            .get_mut(&fingerprint)
            .unwrap()
            .insert(0, long.clone());
        let reused = reuse_compatible_story_take(target.clone(), &mut candidates).unwrap();
        assert_eq!(reused.id, long.id);
        assert_eq!(reused.placement, target.placement);
        assert_eq!(
            reused.materialization_state().unwrap(),
            vibe_cs_domain::TimelineClipMaterializationState::Recorded
        );
        let mut shorter = story_input();
        shorter.duration_seconds = 4.0;
        let reused_short =
            reuse_compatible_story_take(shorter.into_timeline_clip(42.0), &mut candidates).unwrap();
        assert_eq!(reused_short.id, short.id);
        assert_eq!(
            reused_short.materialization_state().unwrap(),
            vibe_cs_domain::TimelineClipMaterializationState::Recorded
        );
    }

    #[test]
    fn cinematic_context_reports_non_pov_camera_feasibility() {
        let highlight = CinematicHighlight {
            id: "demo:highlight".to_owned(),
            round: 7,
            start_tick: 100,
            end_tick: 180,
            player_id: "76561198041683378".to_owned(),
            engagements: Vec::new(),
        };
        let scene = cinematic_scene_from_replay(&highlight, &replay_artifact(3));

        assert_eq!(
            scene.pointer("/cameraFeasibility/highlightSpatialFrameCount"),
            Some(&json!(3))
        );
        assert_eq!(
            scene.pointer("/cameraFeasibility/nonPovSupportedWithoutWiderHandles"),
            Some(&json!(false))
        );
        assert_eq!(
            scene.pointer("/cameraFeasibility/recommendedCameraStyle"),
            Some(&json!("pov"))
        );
        for count in [3, 4] {
            let recommendation = cinematic_scene_from_replay(&highlight, &replay_artifact(count));
            let camera = &recommendation["cameraFeasibility"];
            let style: HlaeCameraStyle =
                serde_json::from_value(camera["recommendedCameraStyle"].clone()).unwrap();
            let intents: Vec<StoryCameraIntent> =
                serde_json::from_value(camera["recommendedCameraIntents"].clone())
                    .expect("recommended style must disclose legal intents");
            assert_ne!(intents.len(), 0);
            for intent in intents {
                let mut input = story_input();
                input.camera_style = style;
                input.camera_intent = intent;
                input
                    .validate_camera_design()
                    .expect("recommended pair must pass the actual validator");
            }
        }
    }

    #[test]
    fn series_highlight_id_is_canonicalized_before_capture() {
        let demo_id = Uuid::from_u128(42);
        assert_eq!(
            canonical_highlight_id(demo_id, &format!("{demo_id}:7:defuse")),
            "7:defuse"
        );
        assert_eq!(canonical_highlight_id(demo_id, "7:defuse"), "7:defuse");
    }

    #[test]
    fn targeted_series_evidence_filters_before_any_global_highlight_cap() {
        let demo_id = Uuid::from_u128(42);
        let highlights = (0..200)
            .map(|index| {
                json!({
                    "id":format!("h-{index}"),
                    "player_id":if index >= 190 { "niko" } else { "other" },
                    "kind":"one_tap",
                    "score":0.9,
                    "start_tick":index,
                    "captureBounds":{"roundStartTick":index,"roundEndTick":index+10,"playerDeathTick":null},
                })
            })
            .collect::<Vec<_>>();
        let series = vec![(
            demo_id,
            json!({"id":demo_id}),
            json!({
                "map_name":"de_mirage",
                "tick_rate":64.0,
                "duration_seconds":100.0,
                "players":[{"steam_id":"niko","name":"NiKo"},{"steam_id":"other","name":"Other"}],
                "highlights":highlights,
            }),
        )];

        let evidence = series_evidence_analysis(&series);
        let result = vibe_cs_agent::query_demo_evidence(
            &evidence,
            &json!({"playerName":"NiKo","kinds":["one_tap"],"maximumHighlights":64}),
        )
        .expect("targeted raw evidence");

        assert_eq!(result["highlights"].as_array().map(Vec::len), Some(10));
        assert_eq!(result["evidence_query"]["matched_highlight_count"], 10);
        assert!(
            result["highlights"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["captureBounds"]["roundStartTick"] == item["start_tick"])
        );
        assert!(
            result["highlights"]
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with(&demo_id.to_string()))))
        );
    }
}
