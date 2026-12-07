use uuid::Uuid;
use vibe_cs_domain::{
    Project, TimelineClip, TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement,
    TimelineTrack, TrackKind, Transform,
};

use crate::{ApiError, ApiResult};

use super::{MulticamSyncMethod, alignment::AngleAlignment};

#[allow(
    clippy::cast_possible_truncation,
    reason = "multicam creation rejects more than nine source angles before this constructor"
)]
pub(super) fn multicam_tracks(
    project: &Project,
    alignments: &[AngleAlignment],
    group_id: Uuid,
    method: MulticamSyncMethod,
    switch_audio: bool,
) -> ApiResult<(Vec<TimelineTrack>, TimelineTrack)> {
    let clips = alignments
        .iter()
        .enumerate()
        .map(|(index, alignment)| {
            multicam_clip(
                alignment,
                group_id,
                index as u32 + 1,
                method,
                switch_audio,
                index == 0,
            )
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let story = TimelineTrack {
        id: project.document.story_track_id,
        name: format!("Angle 1 · {}", alignments[0].asset.name),
        kind: TrackKind::Video,
        order: 0,
        muted: false,
        solo: false,
        volume: 1.0,
        pan: 0.0,
        keyframes: Vec::new(),
        locked: false,
        hidden: false,
        clips: vec![clips[0].clone()],
    };
    let mut tracks = clips
        .into_iter()
        .skip(1)
        .enumerate()
        .map(|(index, clip)| TimelineTrack {
            id: Uuid::new_v4(),
            name: format!("Angle {} · {}", index + 2, alignments[index + 1].asset.name),
            kind: TrackKind::Video,
            order: index as u32 + 1,
            muted: false,
            solo: false,
            volume: 1.0,
            pan: 0.0,
            keyframes: Vec::new(),
            locked: false,
            hidden: false,
            clips: vec![clip],
        })
        .collect::<Vec<_>>();
    if !switch_audio {
        let reference = &alignments[0];
        let mut audio = multicam_clip(reference, group_id, 1, method, false, true)?;
        audio.id = Uuid::new_v4();
        audio.name = format!("Multicam Audio · {}", reference.asset.name);
        audio.placement.volume = 1.0;
        tracks.push(TimelineTrack {
            id: Uuid::new_v4(),
            name: "Multicam Audio".to_owned(),
            kind: TrackKind::Audio,
            order: tracks.len() as u32 + 1,
            muted: false,
            solo: false,
            volume: 1.0,
            pan: 0.0,
            keyframes: Vec::new(),
            locked: false,
            hidden: false,
            clips: vec![audio],
        });
    }
    Ok((tracks, story))
}

fn multicam_clip(
    alignment: &AngleAlignment,
    group_id: Uuid,
    angle: u32,
    method: MulticamSyncMethod,
    switch_audio: bool,
    enabled: bool,
) -> ApiResult<TimelineClip> {
    let media_duration = alignment
        .asset
        .duration_seconds
        .ok_or_else(|| ApiError::invalid("multicam asset duration is unavailable"))?;
    let duration = media_duration - alignment.source_in;
    if duration <= 0.0 {
        return Err(ApiError::invalid(
            "multicam synchronization removes an entire angle",
        ));
    }
    Ok(TimelineClip {
        id: Uuid::new_v4(),
        name: format!("Angle {angle} · {}", alignment.asset.name),
        capture_intent: None,
        material: TimelineClipMaterial::Asset {
            asset_id: alignment.asset.id,
            media_duration_seconds: media_duration,
        },
        placement: TimelinePlacement {
            start: alignment.timeline_start,
            duration,
            source_in: alignment.source_in,
            source_out: media_duration,
            speed: 1.0,
            reverse: false,
            frame_hold_source_time: None,
            volume: if switch_audio { 1.0 } else { 0.0 },
            pan: 0.0,
            enabled,
        },
        transform: Transform::default(),
        effects: Vec::new(),
        transitions: TimelineClipTransitions::default(),
        text: None,
        metadata: serde_json::json!({"multicam":{"group_id":group_id,"angle":angle,"angle_name":alignment.asset.name,"sync_method":method,"switch_audio":switch_audio}}),
        group_id: None,
        link_group_id: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    })
}

pub(super) fn multicam_metadata(clip: &TimelineClip) -> Option<(Uuid, u32, bool)> {
    let value = clip.metadata.get("multicam")?;
    let group_id = Uuid::parse_str(value.get("group_id")?.as_str()?).ok()?;
    let angle = u32::try_from(value.get("angle")?.as_u64()?).ok()?;
    let switch_audio = value.get("switch_audio")?.as_bool()?;
    Some((group_id, angle, switch_audio))
}

pub(super) fn switch_clip_at(
    clip: &TimelineClip,
    time: f64,
    enabled: bool,
    fps: u32,
) -> Vec<TimelineClip> {
    let frame = 1.0 / f64::from(fps);
    let local = time - clip.placement.start;
    if local <= frame / 2.0 {
        let mut clip = clip.clone();
        clip.placement.enabled = enabled;
        return vec![clip];
    }
    if clip.placement.duration - local <= frame / 2.0 {
        return vec![clip.clone()];
    }
    let source_cut = clip.placement.source_in + local;
    let mut left = clip.clone();
    left.placement.duration = local;
    left.placement.source_out = source_cut;
    left.transitions.video_out = None;
    left.transitions.audio_out = None;
    let mut right = clip.clone();
    right.id = Uuid::new_v4();
    right.placement.start = time;
    right.placement.duration -= local;
    right.placement.source_in = source_cut;
    right.placement.enabled = enabled;
    right.transitions.video_in = None;
    right.transitions.audio_in = None;
    vec![left, right]
}
