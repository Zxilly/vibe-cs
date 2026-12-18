use std::collections::HashMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};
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
    pub(super) project_id: Uuid,
    pub(super) base_revision: u64,
    pub(super) summary: String,
    pub(super) scope: ProjectPatchScope,
    pub(super) operations: Vec<ProjectEditOperation>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReplaceStoryTimelineInput {
    pub(super) project_id: Uuid,
    pub(super) base_revision: u64,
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
    pub(super) camera_style: HlaeCameraStyle,
    pub(super) camera_intent: StoryCameraIntent,
    pub(super) rationale: String,
    #[serde(default)]
    pub(super) presentation: Option<StoryPresentationInput>,
}

impl StoryClipInput {
    pub(super) fn validate_camera_design(&self) -> Result<(), String> {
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
            victim_pov: false,
            camera_style: self.camera_style,
            camera_keys: Vec::new(),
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
pub(super) enum StoryCameraIntent {
    PlayerPov,
    EstablishLocation,
    FollowEntry,
    RevealDuel,
    HoldCrossfire,
    RiseAfterClimax,
    TransitionThroughSpace,
}

impl StoryCameraIntent {
    pub(super) const ALL: [Self; 7] = [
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

    pub(super) const fn supports(self, style: HlaeCameraStyle) -> bool {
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
    if let (Some(existing), Some(replanned)) =
        (existing.metadata.as_object(), clip.metadata.as_object_mut())
    {
        for (key, value) in existing {
            if key != "rationale" {
                replanned.insert(key.clone(), value.clone());
            }
        }
    }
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
