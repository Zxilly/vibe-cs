use std::path::PathBuf;

use uuid::Uuid;
use vibe_cs_domain::{
    EditorEffect, EditorKeyframe, EditorSpeedSegment, EditorTransition, Project, TextStyle,
    TimelineClipMaterial, TrackKind, Transform,
};

use crate::CommandSpec;

use super::encoder::{EncoderSelection, SOFTWARE_ENCODER};

#[derive(Debug, Clone, PartialEq)]
pub struct FilterPlan {
    pub command: CommandSpec,
    pub fallback_command: Option<CommandSpec>,
    pub temporary_output: PathBuf,
    pub final_output: PathBuf,
    pub duration_seconds: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorMediaKind {
    Video,
    Audio,
    Image,
    Font,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorMediaSource {
    pub path: PathBuf,
    pub kind: EditorMediaKind,
    pub has_audio: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditorRenderOptions {
    pub encoder: EncoderSelection,
    pub quality: u8,
    pub range_start: Option<f64>,
    pub range_end: Option<f64>,
}

impl Default for EditorRenderOptions {
    fn default() -> Self {
        Self {
            encoder: EncoderSelection {
                primary: SOFTWARE_ENCODER.to_owned(),
                fallback: None,
            },
            quality: 80,
            range_start: None,
            range_end: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimedTextOverlay {
    pub text: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub x: f64,
    pub y: f64,
    pub font_size: f64,
    pub color: String,
    pub background: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SingleInputTranscodeOptions {
    pub duration_seconds: f64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub has_audio: bool,
    pub fade_in_seconds: f64,
    pub fade_out_seconds: f64,
    pub overlays: Vec<TimedTextOverlay>,
    pub encoder: EncoderSelection,
    pub quality: u8,
}

#[derive(Debug)]
pub(super) struct RenderProject {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: u32,
    pub(super) duration_seconds: f64,
    pub(super) tracks: Vec<RenderTrack>,
}

#[derive(Debug)]
pub(super) struct RenderTrack {
    pub(super) kind: TrackKind,
    pub(super) order: u32,
    pub(super) muted: bool,
    pub(super) solo: bool,
    pub(super) volume: f64,
    pub(super) pan: f64,
    pub(super) keyframes: Vec<EditorKeyframe>,
    pub(super) hidden: bool,
    pub(super) clips: Vec<RenderClip>,
}

#[derive(Debug)]
pub(super) struct RenderClip {
    pub(super) id: Uuid,
    pub(super) asset_id: Option<Uuid>,
    pub(super) start: f64,
    pub(super) duration: f64,
    pub(super) source_in: f64,
    pub(super) source_out: f64,
    pub(super) speed: f64,
    pub(super) reverse: bool,
    pub(super) frame_hold_source_time: Option<f64>,
    pub(super) volume: f64,
    pub(super) pan: f64,
    pub(super) transform: Transform,
    pub(super) effects: Vec<EditorEffect>,
    pub(super) video_transition_in: Option<EditorTransition>,
    pub(super) video_transition_out: Option<EditorTransition>,
    pub(super) audio_transition_in: Option<EditorTransition>,
    pub(super) audio_transition_out: Option<EditorTransition>,
    pub(super) text: Option<TextStyle>,
    pub(super) keyframes: Vec<EditorKeyframe>,
    pub(super) speed_segments: Vec<EditorSpeedSegment>,
}

impl From<&Project> for RenderProject {
    fn from(project: &Project) -> Self {
        Self {
            width: project.document.width,
            height: project.document.height,
            fps: project.document.fps,
            duration_seconds: project.document.duration_seconds,
            tracks: project
                .document
                .tracks
                .iter()
                .map(|track| RenderTrack {
                    kind: track.kind,
                    order: track.order,
                    muted: track.muted,
                    solo: track.solo,
                    volume: track.volume,
                    pan: track.pan,
                    keyframes: track.keyframes.clone(),
                    hidden: track.hidden,
                    clips: track
                        .clips
                        .iter()
                        .filter(|clip| clip.placement.enabled)
                        .map(|clip| RenderClip {
                            id: clip.id,
                            asset_id: match clip.material {
                                TimelineClipMaterial::Take { asset_id, .. }
                                | TimelineClipMaterial::Asset { asset_id, .. } => Some(asset_id),
                                TimelineClipMaterial::Sequence { project_id, .. } => {
                                    Some(project_id)
                                }
                                TimelineClipMaterial::Planned => None,
                            },
                            start: clip.placement.start,
                            duration: clip.placement.duration,
                            source_in: clip.placement.source_in,
                            source_out: clip.placement.source_out,
                            speed: clip.placement.speed,
                            reverse: clip.placement.reverse,
                            frame_hold_source_time: clip.placement.frame_hold_source_time,
                            volume: clip.placement.volume,
                            pan: clip.placement.pan,
                            transform: clip.transform.clone(),
                            effects: clip.effects.clone(),
                            video_transition_in: clip.transitions.video_in.clone(),
                            video_transition_out: clip.transitions.video_out.clone(),
                            audio_transition_in: clip.transitions.audio_in.clone(),
                            audio_transition_out: clip.transitions.audio_out.clone(),
                            text: clip.text.clone(),
                            keyframes: clip.keyframes.clone(),
                            speed_segments: clip.speed_segments.clone(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[derive(Debug)]
pub(super) struct PreparedEditorClip<'a> {
    pub(super) track_kind: TrackKind,
    pub(super) track_muted: bool,
    pub(super) track_solo: bool,
    pub(super) track_volume: f64,
    pub(super) track_pan: f64,
    pub(super) track_keyframes: &'a [EditorKeyframe],
    pub(super) clip: &'a RenderClip,
    pub(super) source: Option<&'a EditorMediaSource>,
    pub(super) input_index: Option<usize>,
    pub(super) timeline_start: f64,
    pub(super) sequence_start: f64,
    pub(super) duration: f64,
    pub(super) local_start: f64,
    pub(super) speed_sections: Vec<PreparedSpeedSection>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedSpeedSection {
    pub(super) source_start: f64,
    pub(super) source_end: f64,
    pub(super) speed: f64,
}
