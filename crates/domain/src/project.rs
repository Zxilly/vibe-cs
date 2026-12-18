mod patch;
#[cfg(test)]
mod patch_tests;
#[cfg(test)]
mod tests;
mod validate;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::{
    EditorEffect, EditorKeyframe, EditorMarker, EditorSpeedSegment, HlaeCameraStyle,
    RecordingPresentation, TextStyle, TrackKind, Transform,
};

pub const MAX_PROJECT_SOURCE_DEMOS: usize = 12;

fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// The one persisted editing authority for a video project.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub revision: u64,
    pub document: EditingDocument,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A multitrack document shared by every editing lens and the Agent panel.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct EditingDocument {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_seconds: f64,
    pub story_track_id: Uuid,
    pub tracks: Vec<TimelineTrack>,
    pub markers: Vec<EditorMarker>,
    pub settings: EditingDocumentSettings,
}

/// Project-wide editing inputs that are not Timeline placements.
///
/// Source Demos are explicit because an empty Story Track must still give the
/// Agent enough evidence to plan the first set of capture-ready clips.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct EditingDocumentSettings {
    pub source_demo_ids: Vec<Uuid>,
    pub ripple_sequence_markers: bool,
    pub use_media_proxies: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "mute, solo, lock, and visibility are independent editor track controls"
)]
#[ts(export)]
pub struct TimelineTrack {
    pub id: Uuid,
    pub name: String,
    pub kind: TrackKind,
    pub order: u32,
    pub muted: bool,
    pub solo: bool,
    pub volume: f64,
    pub pan: f64,
    pub keyframes: Vec<EditorKeyframe>,
    pub locked: bool,
    pub hidden: bool,
    pub clips: Vec<TimelineClip>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EditorTransitionKind {
    Fade,
    Dip,
    Flash,
    Zoom,
    Wipe,
    Slide,
    Blur,
    Glitch,
    Spin,
    ConstantPower,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct EditorTransition {
    pub kind: EditorTransitionKind,
    pub duration_seconds: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TimelineClipTransitions {
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub video_in: Option<EditorTransition>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub video_out: Option<EditorTransition>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub audio_in: Option<EditorTransition>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub audio_out: Option<EditorTransition>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TimelineClip {
    pub id: Uuid,
    pub name: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub capture_intent: Option<CaptureIntent>,
    pub material: TimelineClipMaterial,
    pub placement: TimelinePlacement,
    pub transform: Transform,
    pub effects: Vec<EditorEffect>,
    pub transitions: TimelineClipTransitions,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub text: Option<TextStyle>,
    pub metadata: serde_json::Value,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub group_id: Option<Uuid>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub link_group_id: Option<Uuid>,
    pub keyframes: Vec<EditorKeyframe>,
    pub speed_segments: Vec<EditorSpeedSegment>,
}

/// Footage-producing fields. Timeline placement is deliberately absent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CaptureIntent {
    pub demo_id: Uuid,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub highlight_id: Option<String>,
    pub player_id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub pre_roll_seconds: f64,
    pub post_roll_seconds: f64,
    pub victim_pov: bool,
    pub camera_style: HlaeCameraStyle,
    #[serde(default)]
    pub camera_keys: Vec<crate::FreeCameraKey>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub presentation: Option<RecordingPresentation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TimelinePlacement {
    pub start: f64,
    pub duration: f64,
    pub source_in: f64,
    pub source_out: f64,
    pub speed: f64,
    pub reverse: bool,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub frame_hold_source_time: Option<f64>,
    pub volume: f64,
    pub pan: f64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TimelineClipMaterial {
    Planned,
    Sequence {
        project_id: Uuid,
        project_revision: u64,
        media_duration_seconds: f64,
    },
    Take {
        take_id: Uuid,
        asset_id: Uuid,
        capture_fingerprint: String,
        media_duration_seconds: f64,
    },
    Asset {
        asset_id: Uuid,
        media_duration_seconds: f64,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TimelineClipMaterializationState {
    Unbound,
    Unrecorded,
    Recorded,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ProjectPatch {
    pub project_id: Uuid,
    pub base_revision: u64,
    pub scope: ProjectPatchScope,
    pub author: ProjectChangeAuthor,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub reverts_change_group_id: Option<Uuid>,
    pub summary: String,
    pub operations: Vec<ProjectEditOperation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectPatchScope {
    Project,
    Track { track_id: Uuid },
    TimeRange { start: f64, end: f64 },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectChangeAuthor {
    Human,
    Agent { session_id: Uuid, turn_id: Uuid },
    System { operation_id: Uuid },
}

/// Closed editing vocabulary shared by human controls and high-level Agent operations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(tag = "op", rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectEditOperation {
    RenameProject {
        name: String,
    },
    ReplaceSettings {
        settings: EditingDocumentSettings,
    },
    ReplaceMarkers {
        markers: Vec<EditorMarker>,
    },
    InsertTrack {
        index: usize,
        track: Box<TimelineTrack>,
    },
    RemoveTrack {
        track_id: Uuid,
    },
    ReplaceTrack {
        track_id: Uuid,
        track: Box<TimelineTrack>,
    },
    ReorderTracks {
        track_ids: Vec<Uuid>,
    },
    InsertClip {
        track_id: Uuid,
        index: usize,
        clip: Box<TimelineClip>,
    },
    RemoveClip {
        clip_id: Uuid,
    },
    ReplaceClip {
        clip_id: Uuid,
        clip: Box<TimelineClip>,
    },
    MoveClip {
        clip_id: Uuid,
        to_track_id: Uuid,
        index: usize,
    },
    ReplaceTrackClips {
        track_id: Uuid,
        clips: Vec<TimelineClip>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectChangeGroupStatus {
    Completed,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ProjectChangeGroup {
    pub id: Uuid,
    pub project_id: Uuid,
    pub from_revision: u64,
    pub to_revision: u64,
    pub author: ProjectChangeAuthor,
    pub status: ProjectChangeGroupStatus,
    pub summary: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub reverts_change_group_id: Option<Uuid>,
    pub operations: Vec<ProjectEditOperation>,
    pub inverse_operations: Vec<ProjectEditOperation>,
    pub created_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ProjectEditLease {
    pub id: Uuid,
    pub project_id: Uuid,
    pub session_id: Uuid,
    pub turn_id: Uuid,
    pub base_revision: u64,
    pub acquired_at: DateTime<Utc>,
    pub heartbeat_at: DateTime<Utc>,
}
