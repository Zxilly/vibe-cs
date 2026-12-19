use std::collections::HashMap;

use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{
    CaptureIntent, HlaeCameraStyle, ProjectEditOperation, ProjectPatch, ProjectPatchScope,
    RecordingDefaults, RecordingPresentation, RecordingVoicePolicy, TimelineClip,
    TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement, Transform,
};

use super::cinematic::canonical_highlight_id;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AgentProjectPatchInput {
    #[serde(default, rename = "projectId")]
    pub(super) _project_id: Option<Uuid>,
    #[serde(default)]
    pub(super) base_revision: Option<u64>,
    pub(super) summary: String,
    #[serde(default)]
    pub(super) scope: Option<ProjectPatchScope>,
    pub(super) operations: Vec<ProjectEditOperation>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReplaceStoryTimelineInput {
    #[serde(default, rename = "projectId")]
    pub(super) _project_id: Option<Uuid>,
    #[serde(default)]
    pub(super) base_revision: Option<u64>,
    pub(super) summary: String,
    pub(super) clips: Vec<StoryClipInput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StoryClipInput {
    pub(super) name: String,
    pub(super) demo_id: Uuid,
    #[serde(default)]
    pub(super) highlight_id: Option<String>,
    pub(super) player_id: String,
    pub(super) start_tick: u64,
    pub(super) end_tick: u64,
    #[serde(default)]
    pub(super) pre_roll_seconds: f64,
    #[serde(default)]
    pub(super) post_roll_seconds: f64,
    pub(super) duration_seconds: f64,
    #[serde(default)]
    pub(super) source_in_seconds: f64,
    #[serde(default)]
    pub(super) victim_pov: bool,
    pub(super) camera_style: HlaeCameraStyle,
    #[serde(default)]
    pub(super) camera_keys: Vec<vibe_cs_domain::FreeCameraKey>,
    #[serde(default)]
    pub(super) presentation: Option<StoryPresentationInput>,
}

impl StoryClipInput {
    pub(super) fn validate_camera_design(&self) -> Result<(), String> {
        if matches!(self.camera_style, HlaeCameraStyle::Free) && self.camera_keys.len() < 2 {
            return Err(format!(
                "clip '{}' uses free camera style and requires at least 2 cameraKeys",
                self.name
            ));
        }
        Ok(())
    }

    pub(super) fn capture_intent(&self) -> CaptureIntent {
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
            victim_pov: self.victim_pov,
            camera_style: self.camera_style,
            camera_keys: self.camera_keys.clone(),
            presentation: self.presentation.map(Into::into),
        }
    }

    pub(super) fn into_timeline_clip(self, start: f64) -> TimelineClip {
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
            metadata: json!({}),
            group_id: None,
            link_group_id: None,
            keyframes: Vec::new(),
            speed_segments: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StoryPresentationInput {
    pub(super) camera_fov: f64,
    pub(super) viewmodel_fov: f64,
    pub(super) flash_alpha: u8,
    pub(super) show_hud: bool,
    pub(super) show_radar: bool,
    pub(super) voice: RecordingVoicePolicy,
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

pub(super) fn story_take_candidates(
    project: &vibe_cs_domain::Project,
) -> HashMap<String, Vec<TimelineClip>> {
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

pub(super) fn reuse_compatible_story_take(
    mut clip: TimelineClip,
    candidates: &mut HashMap<String, Vec<TimelineClip>>,
    recording_defaults: &RecordingDefaults,
) -> Result<TimelineClip, String> {
    let fingerprint = clip
        .capture_intent
        .as_ref()
        .ok_or_else(|| "Story clip is missing its Capture Intent".to_owned())?
        .fingerprint(recording_defaults)
        .map_err(|error| format!("unable to fingerprint Story clip: {error}"))?;
    let Some(available) = candidates.get_mut(&fingerprint) else {
        return Ok(clip);
    };
    let mut covering_index = None;
    for (index, existing) in available.iter().enumerate().rev() {
        let mut proposed = clip.clone();
        proposed.material = existing.material.clone();
        if proposed
            .materialization_state(recording_defaults)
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
    clip.metadata = existing.metadata;
    clip.with_recorded_take(
        take_id,
        asset_id,
        media_duration_seconds,
        recording_defaults,
    )
    .map_err(|error| format!("unable to reuse compatible Story Take: {error}"))
}

pub(super) async fn apply_agent_patch(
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
