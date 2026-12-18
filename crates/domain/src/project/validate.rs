use std::collections::HashSet;

use uuid::Uuid;

use crate::{
    DomainError, MAX_EDITOR_CLIP_SPEED, MAX_EDITOR_KEYFRAMES_PER_CLIP,
    MAX_EDITOR_PROJECT_DURATION_SECONDS, MAX_EDITOR_SPEED_SEGMENTS, MIN_EDITOR_CLIP_SPEED,
    RecordingRequest, TrackKind,
};

use super::{
    CaptureIntent, EditingDocument, EditorTransitionKind, MAX_PROJECT_SOURCE_DEMOS, TimelineClip,
    TimelineClipMaterial, TimelineClipMaterializationState, TimelinePlacement,
};

impl CaptureIntent {
    fn recording_request(&self, id: Uuid, title: &str) -> RecordingRequest {
        RecordingRequest {
            id: Some(id),
            demo_id: self.demo_id,
            highlight_id: self.highlight_id.clone(),
            player_id: self.player_id.clone(),
            title: title.to_owned(),
            start_tick: self.start_tick,
            end_tick: self.end_tick,
            pre_roll_seconds: self.pre_roll_seconds,
            post_roll_seconds: self.post_roll_seconds,
            victim_pov: self.victim_pov,
            camera_style: self.camera_style,
            camera_keys: self.camera_keys.clone(),
            presentation: self.presentation,
        }
    }

    /// Validates recording-facing fields.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when the capture intent cannot be recorded.
    pub fn validate(&self) -> Result<(), DomainError> {
        self.recording_request(Uuid::nil(), "capture intent")
            .validate()
    }

    /// Returns the stable footage-producing fingerprint under the given global recording defaults.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::Internal`] only when the closed capture document cannot be serialized.
    pub fn fingerprint(&self, defaults: &crate::RecordingDefaults) -> Result<String, DomainError> {
        self.recording_request(Uuid::nil(), "capture intent")
            .spec_fingerprint(defaults)
    }

    #[must_use]
    pub fn into_recording_request(self, id: Uuid, title: &str) -> RecordingRequest {
        self.recording_request(id, title)
    }
}

impl TimelineClip {
    /// Computes materialization from capture identity, effective global recording
    /// defaults, and real media coverage.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::Internal`] only when a capture fingerprint cannot be produced.
    pub fn materialization_state(
        &self,
        defaults: &crate::RecordingDefaults,
    ) -> Result<TimelineClipMaterializationState, DomainError> {
        match &self.material {
            TimelineClipMaterial::Planned => Ok(if self.capture_intent.is_some() {
                TimelineClipMaterializationState::Unrecorded
            } else {
                TimelineClipMaterializationState::Unbound
            }),
            TimelineClipMaterial::Take {
                capture_fingerprint,
                media_duration_seconds,
                ..
            } => {
                let Some(intent) = &self.capture_intent else {
                    return Ok(TimelineClipMaterializationState::Stale);
                };
                Ok(
                    if intent.fingerprint(defaults)? == *capture_fingerprint
                        && placement_fits_media(&self.placement, *media_duration_seconds)
                    {
                        TimelineClipMaterializationState::Recorded
                    } else {
                        TimelineClipMaterializationState::Stale
                    },
                )
            }
            TimelineClipMaterial::Sequence {
                media_duration_seconds,
                ..
            }
            | TimelineClipMaterial::Asset {
                media_duration_seconds,
                ..
            } => Ok(
                if placement_fits_media(&self.placement, *media_duration_seconds) {
                    TimelineClipMaterializationState::Recorded
                } else {
                    TimelineClipMaterializationState::Stale
                },
            ),
        }
    }

    /// Returns whether this clip's authored source range fits inside a candidate
    /// media file of `media_duration_seconds`.
    #[must_use]
    pub fn placement_fits_media(&self, media_duration_seconds: f64) -> bool {
        placement_fits_media(&self.placement, media_duration_seconds)
    }

    /// Attaches the recorded media truth without changing the authored placement.
    /// A short Take remains stale until the user changes the edit or records sufficient
    /// media. Recording completion never implies permission to trim or retime a clip.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when the clip or media duration is invalid
    /// or the clip has no Capture Intent.
    pub fn with_recorded_take(
        &self,
        take_id: Uuid,
        asset_id: Uuid,
        media_duration_seconds: f64,
        defaults: &crate::RecordingDefaults,
    ) -> Result<Self, DomainError> {
        validate_media_duration(media_duration_seconds)?;
        let intent = self
            .capture_intent
            .as_ref()
            .ok_or_else(|| invalid("recorded Take requires a Capture Intent"))?;
        let mut recorded = self.clone();
        recorded.material = TimelineClipMaterial::Take {
            take_id,
            asset_id,
            capture_fingerprint: intent.fingerprint(defaults)?,
            media_duration_seconds,
        };
        validate_clip(&recorded)?;
        Ok(recorded)
    }
}

impl EditingDocument {
    /// Checks renderer and identity invariants for the canonical document.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when the timeline cannot be edited or rendered.
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.width == 0 || self.height == 0 || self.width > 16_384 || self.height > 16_384 {
            return Err(invalid("canvas dimensions must be between 1 and 16384"));
        }
        if !(1..=240).contains(&self.fps) {
            return Err(invalid("frame rate must be between 1 and 240"));
        }
        if !self.duration_seconds.is_finite()
            || !(0.0..=MAX_EDITOR_PROJECT_DURATION_SECONDS).contains(&self.duration_seconds)
        {
            return Err(invalid("project duration is outside the supported range"));
        }
        if (self.duration_seconds - derived_document_duration(self)).abs() > 0.001 {
            return Err(invalid(
                "project duration does not match the enabled timeline clips",
            ));
        }
        let story = self
            .tracks
            .iter()
            .find(|track| track.id == self.story_track_id)
            .ok_or_else(|| invalid("story track does not exist"))?;
        if story.kind != TrackKind::Video {
            return Err(invalid("story track must be a video track"));
        }
        if self.settings.source_demo_ids.len() > MAX_PROJECT_SOURCE_DEMOS {
            return Err(invalid(
                "project cannot reference more than 12 source demos",
            ));
        }
        if self
            .settings
            .source_demo_ids
            .iter()
            .copied()
            .collect::<HashSet<_>>()
            .len()
            != self.settings.source_demo_ids.len()
        {
            return Err(invalid("project source demo identities must be unique"));
        }
        crate::validate_editor_markers(&self.markers, MAX_EDITOR_PROJECT_DURATION_SECONDS)?;

        let mut track_ids = HashSet::new();
        let mut clip_ids = HashSet::new();
        for track in &self.tracks {
            let mut keyframe_ids = HashSet::new();
            if !track_ids.insert(track.id) {
                return Err(invalid("track identities must be unique"));
            }
            if track.name.trim().is_empty() {
                return Err(invalid("track name cannot be empty"));
            }
            if !track.volume.is_finite()
                || !(0.0..=4.0).contains(&track.volume)
                || !track.pan.is_finite()
                || !(-1.0..=1.0).contains(&track.pan)
                || track.keyframes.len() > MAX_EDITOR_KEYFRAMES_PER_CLIP
                || track.keyframes.iter().any(|keyframe| {
                    !keyframe_ids.insert(keyframe.id)
                        || !matches!(
                            keyframe.property,
                            crate::EditorKeyframeProperty::Volume
                                | crate::EditorKeyframeProperty::Pan
                        )
                        || !keyframe.time.is_finite()
                        || !(0.0..=self.duration_seconds).contains(&keyframe.time)
                        || !keyframe.value.is_finite()
                        || !keyframe.in_tangent.is_finite()
                        || !keyframe.out_tangent.is_finite()
                        || (keyframe.property == crate::EditorKeyframeProperty::Volume
                            && !(0.0..=4.0).contains(&keyframe.value))
                        || (keyframe.property == crate::EditorKeyframeProperty::Pan
                            && !(-1.0..=1.0).contains(&keyframe.value))
                })
            {
                return Err(invalid("track audio automation is invalid"));
            }
            for clip in &track.clips {
                if !clip_ids.insert(clip.id) {
                    return Err(invalid("clip identities must be unique"));
                }
                if matches!(track.kind, TrackKind::Text | TrackKind::Caption)
                    && (clip.text.is_none()
                        || !matches!(&clip.material, TimelineClipMaterial::Planned))
                {
                    return Err(invalid(
                        "text and caption tracks accept only generated text clips",
                    ));
                }
                validate_clip(clip)?;
            }
        }
        Ok(())
    }
}

fn validate_clip(clip: &TimelineClip) -> Result<(), DomainError> {
    if clip.name.trim().is_empty() {
        return Err(invalid("clip name cannot be empty"));
    }
    let placement = &clip.placement;
    if ![
        placement.start,
        placement.duration,
        placement.source_in,
        placement.source_out,
        placement.speed,
        placement.volume,
        placement.pan,
    ]
    .into_iter()
    .all(f64::is_finite)
        || placement.start < 0.0
        || placement.duration < 0.0
        || placement.source_in < 0.0
        || placement.source_out < placement.source_in
        || !(MIN_EDITOR_CLIP_SPEED..=MAX_EDITOR_CLIP_SPEED).contains(&placement.speed)
        || placement.frame_hold_source_time.is_some_and(|time| {
            !time.is_finite() || time < placement.source_in || time > placement.source_out
        })
        || ((placement.reverse || placement.frame_hold_source_time.is_some())
            && !clip.speed_segments.is_empty())
        || placement.volume < 0.0
        || placement.volume > 4.0
        || !(-1.0..=1.0).contains(&placement.pan)
    {
        return Err(invalid("clip placement is invalid"));
    }
    if clip.keyframes.len() > MAX_EDITOR_KEYFRAMES_PER_CLIP {
        return Err(invalid("clip has too many keyframes"));
    }
    let mut keyframe_ids = HashSet::new();
    if clip.keyframes.iter().any(|keyframe| {
        !keyframe_ids.insert(keyframe.id)
            || !keyframe.time.is_finite()
            || !(0.0..=placement.duration).contains(&keyframe.time)
            || !keyframe.value.is_finite()
            || !keyframe.in_tangent.is_finite()
            || !keyframe.out_tangent.is_finite()
            || (keyframe.property == crate::EditorKeyframeProperty::Volume
                && !(0.0..=4.0).contains(&keyframe.value))
            || (keyframe.property == crate::EditorKeyframeProperty::Pan
                && !(-1.0..=1.0).contains(&keyframe.value))
    }) {
        return Err(invalid("clip keyframes are invalid"));
    }
    let video_transitions = [
        clip.transitions.video_in.as_ref(),
        clip.transitions.video_out.as_ref(),
    ];
    let audio_transitions = [
        clip.transitions.audio_in.as_ref(),
        clip.transitions.audio_out.as_ref(),
    ];
    for transition in video_transitions.into_iter().flatten() {
        if !transition.duration_seconds.is_finite()
            || !(0.05..=5.0).contains(&transition.duration_seconds)
            || transition.duration_seconds >= placement.duration
            || transition.kind == EditorTransitionKind::ConstantPower
        {
            return Err(invalid("video transition is invalid"));
        }
    }
    for transition in audio_transitions.into_iter().flatten() {
        if !transition.duration_seconds.is_finite()
            || !(0.05..=5.0).contains(&transition.duration_seconds)
            || transition.duration_seconds >= placement.duration
            || !matches!(
                transition.kind,
                EditorTransitionKind::Fade | EditorTransitionKind::ConstantPower
            )
        {
            return Err(invalid("audio transition is invalid"));
        }
    }
    if clip
        .transitions
        .video_in
        .as_ref()
        .zip(clip.transitions.video_out.as_ref())
        .is_some_and(|(left, right)| {
            left.duration_seconds + right.duration_seconds >= placement.duration
        })
        || clip
            .transitions
            .audio_in
            .as_ref()
            .zip(clip.transitions.audio_out.as_ref())
            .is_some_and(|(left, right)| {
                left.duration_seconds + right.duration_seconds >= placement.duration
            })
    {
        return Err(invalid("clip transitions overlap across the whole clip"));
    }
    if clip.speed_segments.len() > MAX_EDITOR_SPEED_SEGMENTS {
        return Err(invalid("clip has too many speed segments"));
    }
    if clip.speed_segments.is_empty() {
        if placement.frame_hold_source_time.is_none()
            && ((placement.source_out - placement.source_in) - placement.duration * placement.speed)
                .abs()
                > 0.001
        {
            return Err(invalid(
                "constant-speed clip duration must match its source range",
            ));
        }
    } else {
        let mut segment_ids = HashSet::new();
        let mut expected_start = 0.0;
        let mut source_duration = 0.0;
        for segment in &clip.speed_segments {
            if !segment_ids.insert(segment.id)
                || ![segment.start, segment.end, segment.speed]
                    .into_iter()
                    .all(f64::is_finite)
                || (segment.start - expected_start).abs() > 0.001
                || segment.end <= segment.start
                || !(MIN_EDITOR_CLIP_SPEED..=MAX_EDITOR_CLIP_SPEED).contains(&segment.speed)
            {
                return Err(invalid("clip speed segments are invalid"));
            }
            source_duration += (segment.end - segment.start) * segment.speed;
            expected_start = segment.end;
        }
        if (expected_start - placement.duration).abs() > 0.001
            || (source_duration - (placement.source_out - placement.source_in)).abs() > 0.001
        {
            return Err(invalid(
                "clip speed segments must cover the Timeline and source range",
            ));
        }
    }
    if let Some(intent) = &clip.capture_intent {
        intent.validate()?;
    }
    match &clip.material {
        TimelineClipMaterial::Take {
            capture_fingerprint,
            media_duration_seconds,
            ..
        } => {
            if !valid_fingerprint(capture_fingerprint) {
                return Err(invalid("take fingerprint must be lowercase SHA-256"));
            }
            validate_media_duration(*media_duration_seconds)?;
        }
        TimelineClipMaterial::Asset {
            media_duration_seconds,
            ..
        } => validate_media_duration(*media_duration_seconds)?,
        TimelineClipMaterial::Sequence {
            project_id,
            project_revision,
            media_duration_seconds,
        } => {
            if project_id.is_nil() || *project_revision == 0 {
                return Err(invalid(
                    "nested sequence identity and revision are required",
                ));
            }
            validate_media_duration(*media_duration_seconds)?;
        }
        TimelineClipMaterial::Planned => {}
    }
    Ok(())
}

fn validate_media_duration(duration: f64) -> Result<(), DomainError> {
    if !duration.is_finite() || !(0.0..=MAX_EDITOR_PROJECT_DURATION_SECONDS).contains(&duration) {
        return Err(invalid("media duration is outside the supported range"));
    }
    Ok(())
}

fn placement_fits_media(placement: &TimelinePlacement, media_duration: f64) -> bool {
    placement.source_in >= 0.0
        && placement.source_out >= placement.source_in
        && placement.source_out <= media_duration
}

fn valid_fingerprint(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn invalid(message: &str) -> DomainError {
    DomainError::InvalidInput(message.to_owned())
}

pub(super) fn derived_document_duration(document: &EditingDocument) -> f64 {
    document
        .tracks
        .iter()
        .flat_map(|track| &track.clips)
        .filter(|clip| clip.placement.enabled)
        .map(|clip| clip.placement.start + clip.placement.duration)
        .fold(0.0, f64::max)
}
