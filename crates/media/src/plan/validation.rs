use serde_json::Value;
use vibe_cs_domain::{
    EditorEffect, EditorKeyframeProperty, EditorTransition, EditorTransitionKind, TextStyle,
    TrackKind, Transform,
};

use crate::{MediaError, MediaResult};

use super::{
    keyframes::clip_has_keyframes,
    model::{EditorMediaKind, EditorMediaSource, RenderClip},
    text::ffmpeg_color,
};

pub(super) fn validate_editor_clip(clip: &RenderClip) -> MediaResult<()> {
    if !clip.start.is_finite()
        || !clip.duration.is_finite()
        || clip.start < 0.0
        || clip.duration <= 0.0
        || !clip.source_in.is_finite()
        || !clip.source_out.is_finite()
        || clip.source_in < 0.0
        || clip.source_out <= clip.source_in
    {
        return Err(MediaError::InvalidInput(format!(
            "invalid timing for editor clip {}",
            clip.id
        )));
    }
    validate_finite_range(clip.speed, 0.05, 16.0, "clip speed")?;
    validate_finite_range(clip.volume, 0.0, 4.0, "clip volume")?;
    validate_transform(&clip.transform)?;
    for transition in [
        clip.video_transition_in.as_ref(),
        clip.video_transition_out.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        let _ = validated_transition_duration(transition, clip.duration)?;
        if transition.kind == EditorTransitionKind::ConstantPower {
            return Err(MediaError::InvalidInput(
                "constant power is an audio-only transition".to_owned(),
            ));
        }
    }
    for transition in [
        clip.audio_transition_in.as_ref(),
        clip.audio_transition_out.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        let _ = validated_transition_duration(transition, clip.duration)?;
        if !matches!(
            transition.kind,
            EditorTransitionKind::Fade | EditorTransitionKind::ConstantPower
        ) {
            return Err(MediaError::InvalidInput(
                "audio clips support fade or constant power transitions".to_owned(),
            ));
        }
    }
    for effect in &clip.effects {
        validate_effect(effect)?;
    }
    Ok(())
}

pub(super) fn validate_editor_media_combination(
    track_kind: TrackKind,
    clip: &RenderClip,
    source: Option<&EditorMediaSource>,
) -> MediaResult<()> {
    let transform_properties = [
        EditorKeyframeProperty::X,
        EditorKeyframeProperty::Y,
        EditorKeyframeProperty::ScaleX,
        EditorKeyframeProperty::ScaleY,
        EditorKeyframeProperty::Rotation,
        EditorKeyframeProperty::Opacity,
    ];
    if track_kind == TrackKind::Audio && clip_has_keyframes(clip, &transform_properties) {
        return Err(MediaError::InvalidInput(format!(
            "audio clip {} cannot use visual transform keyframes",
            clip.id
        )));
    }
    if clip.text.is_some()
        && clip_has_keyframes(
            clip,
            &[
                EditorKeyframeProperty::ScaleX,
                EditorKeyframeProperty::ScaleY,
                EditorKeyframeProperty::Rotation,
                EditorKeyframeProperty::Volume,
            ],
        )
    {
        return Err(MediaError::InvalidInput(format!(
            "text clip {} supports only position and opacity keyframes",
            clip.id
        )));
    }
    if clip_has_keyframes(
        clip,
        &[
            EditorKeyframeProperty::ScaleX,
            EditorKeyframeProperty::ScaleY,
        ],
    ) && (clip.transform.rotation.abs() > 0.000_001
        || clip_has_keyframes(clip, &[EditorKeyframeProperty::Rotation]))
    {
        return Err(MediaError::InvalidInput(format!(
            "clip {} cannot combine animated scale with rotation",
            clip.id
        )));
    }
    if let Some(source) = source {
        if source.kind == EditorMediaKind::Image && !clip.speed_segments.is_empty() {
            return Err(MediaError::InvalidInput(format!(
                "image clip {} cannot use speed segments",
                clip.id
            )));
        }
        if clip_has_keyframes(clip, &[EditorKeyframeProperty::Volume])
            && (source.kind == EditorMediaKind::Image || !source.has_audio)
        {
            return Err(MediaError::InvalidInput(format!(
                "clip {} cannot animate volume because its source has no audio",
                clip.id
            )));
        }
    }
    Ok(())
}

fn validate_transform(transform: &Transform) -> MediaResult<()> {
    for (value, name) in [
        (transform.x, "transform x"),
        (transform.y, "transform y"),
        (transform.rotation, "rotation"),
    ] {
        if !value.is_finite() {
            return Err(MediaError::InvalidInput(format!("{name} must be finite")));
        }
    }
    validate_finite_range(transform.scale_x, 0.01, 10.0, "horizontal scale")?;
    validate_finite_range(transform.scale_y, 0.01, 10.0, "vertical scale")?;
    validate_finite_range(transform.opacity, 0.0, 1.0, "opacity")
}

pub(super) fn validate_text_style(text: &TextStyle) -> MediaResult<()> {
    validate_text_length(text.content.trim(), 1_000, "text content")?;
    validate_text_length(text.font_family.trim(), 100, "font family")?;
    if !text
        .font_family
        .chars()
        .all(|character| character.is_alphanumeric() || " -_".contains(character))
    {
        return Err(MediaError::InvalidInput(
            "font family contains unsupported characters".to_owned(),
        ));
    }
    validate_finite_range(text.font_size, 6.0, 512.0, "font size")?;
    ffmpeg_color(&text.color)?;
    if let Some(background) = text.background.as_deref() {
        ffmpeg_color(background)?;
    }
    Ok(())
}

pub(super) fn validate_text_length(text: &str, maximum: usize, name: &str) -> MediaResult<()> {
    let length = text.chars().count();
    if length == 0 || length > maximum {
        Err(MediaError::InvalidInput(format!(
            "{name} must contain between 1 and {maximum} characters"
        )))
    } else {
        Ok(())
    }
}

fn validate_effect(effect: &EditorEffect) -> MediaResult<()> {
    if !effect.enabled {
        return Ok(());
    }
    match effect.kind.as_str() {
        "color_adjust" => {
            effect_number(&effect.parameters, "brightness", -1.0, 1.0, 0.0)?;
            effect_number(&effect.parameters, "contrast", 0.0, 3.0, 1.0)?;
            effect_number(&effect.parameters, "saturation", 0.0, 3.0, 1.0)?;
            Ok(())
        }
        "grayscale" => Ok(()),
        "blur" => effect_number(&effect.parameters, "radius", 0.0, 20.0, 0.0).map(drop),
        kind => Err(MediaError::InvalidInput(format!(
            "unsupported enabled editor effect: {kind}"
        ))),
    }
}

pub(super) fn effect_number(
    parameters: &Value,
    key: &str,
    minimum: f64,
    maximum: f64,
    default: f64,
) -> MediaResult<f64> {
    let value = parameters
        .get(key)
        .map_or(default, |value| value.as_f64().unwrap_or(f64::NAN));
    validate_finite_range(value, minimum, maximum, key)?;
    Ok(value)
}

pub(super) fn validated_transition_duration(
    transition: &EditorTransition,
    clip_duration: f64,
) -> MediaResult<f64> {
    validate_finite_range(
        transition.duration_seconds,
        0.05,
        5.0,
        "transition duration",
    )?;
    if transition.duration_seconds >= clip_duration {
        return Err(MediaError::InvalidInput(format!(
            "transition duration {:.6} is longer than the rendered clip",
            transition.duration_seconds
        )));
    }
    Ok(transition.duration_seconds)
}

pub(super) fn validate_dimensions(width: u32, height: u32, fps: u32) -> MediaResult<()> {
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 || !(1..=240).contains(&fps) {
        Err(MediaError::InvalidInput(
            "invalid dimensions or frame rate".to_owned(),
        ))
    } else {
        Ok(())
    }
}

pub(super) fn validate_finite_range(
    value: f64,
    minimum: f64,
    maximum: f64,
    name: &str,
) -> MediaResult<()> {
    if value.is_finite() && (minimum..=maximum).contains(&value) {
        Ok(())
    } else {
        Err(MediaError::InvalidInput(format!(
            "{name} must be between {minimum} and {maximum}"
        )))
    }
}
