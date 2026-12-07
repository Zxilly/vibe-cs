use std::{collections::HashMap, fmt::Write as _, hash::BuildHasher, path::Path};

use vibe_cs_domain::{EditorKeyframeProperty, TextStyle};

use crate::{MediaError, MediaResult};

use super::{
    keyframes::keyframe_expression,
    model::{EditorMediaKind, EditorMediaSource, PreparedEditorClip},
    validation::validate_text_style,
};

pub(super) fn build_text_filter(
    input_label: &str,
    output_label: &str,
    item: &PreparedEditorClip<'_>,
    text: &TextStyle,
    assets: &HashMap<String, EditorMediaSource, impl BuildHasher>,
) -> MediaResult<String> {
    if item.clip.video_transition_in.is_some()
        || item.clip.video_transition_out.is_some()
        || item.clip.audio_transition_in.is_some()
        || item.clip.audio_transition_out.is_some()
    {
        return Err(MediaError::InvalidInput(
            "text transitions are not supported; animate opacity on an overlay asset instead"
                .to_owned(),
        ));
    }
    validate_text_style(text)?;
    let transform = &item.clip.transform;
    if (transform.scale_x - 1.0).abs() > 0.000_001
        || (transform.scale_y - 1.0).abs() > 0.000_001
        || transform.rotation.abs() > 0.000_001
    {
        return Err(MediaError::InvalidInput(
            "text clips support position and opacity; use font size for text scale".to_owned(),
        ));
    }
    let escaped_text = escape_filter_value(&text.content)?;
    let font_path = text
        .font_asset_id
        .map(|id| {
            let source = assets
                .get(&id.to_string())
                .ok_or_else(|| MediaError::InvalidInput(format!("font asset {id} has no file")))?;
            if source.kind != EditorMediaKind::Font {
                return Err(MediaError::InvalidInput(format!(
                    "asset {id} is not a supported font"
                )));
            }
            Ok(source.path.as_path())
        })
        .transpose()?;
    let font = font_filter_option(&text.font_family, font_path)?;
    let color = ffmpeg_color(&text.color)?;
    let local_time = format!("t-{:.6}+{:.6}", item.timeline_start, item.local_start);
    let animated_x = keyframe_expression(
        item.clip,
        EditorKeyframeProperty::X,
        &local_time,
        transform.x,
    );
    let animated_y = keyframe_expression(
        item.clip,
        EditorKeyframeProperty::Y,
        &local_time,
        transform.y,
    );
    let opacity = keyframe_expression(
        item.clip,
        EditorKeyframeProperty::Opacity,
        &local_time,
        transform.opacity,
    );
    let x = match text.align.to_ascii_lowercase().as_str() {
        "left" => format!("20+({animated_x})"),
        "center" => format!("(w-text_w)/2+({animated_x})"),
        "right" => format!("w-text_w-20+({animated_x})"),
        _ => {
            return Err(MediaError::InvalidInput(
                "text align must be left, center, or right".to_owned(),
            ));
        }
    };
    let y = format!("(h-text_h)/2+({animated_y})");
    let mut filter = format!(
        "[{input_label}]drawtext={font}:text='{escaped_text}':expansion=none:fontsize={:.4}:fontcolor={color}:alpha='{opacity}':x='{x}':y='{y}'",
        text.font_size
    );
    if let Some(background) = text.background.as_deref() {
        let background = ffmpeg_color(background)?;
        let _ = write!(filter, ":box=1:boxcolor={background}@0.75:boxborderw=12");
    }
    let _ = write!(
        filter,
        ":enable='between(t,{:.6},{:.6})'[{output_label}]",
        item.timeline_start,
        item.timeline_start + item.duration
    );
    Ok(filter)
}

pub(super) fn ffmpeg_color(value: &str) -> MediaResult<String> {
    let value = value.trim();
    let hex = value.strip_prefix('#').unwrap_or(value);
    if (hex.len() == 6 || hex.len() == 8)
        && hex.chars().all(|character| character.is_ascii_hexdigit())
    {
        Ok(format!("0x{}", hex.to_ascii_uppercase()))
    } else {
        Err(MediaError::InvalidInput(
            "colors must be #RRGGBB or #RRGGBBAA".to_owned(),
        ))
    }
}

pub(super) fn font_filter_option(family: &str, custom_path: Option<&Path>) -> MediaResult<String> {
    if let Some(path) = custom_path {
        crate::validate_font_file(path)?;
        return Ok(format!(
            "fontfile='{}'",
            escape_filter_value(path.to_string_lossy().as_ref())?
        ));
    }
    let candidates: &[&str] = if cfg!(windows) {
        &["C:/Windows/Fonts/arial.ttf", "C:/Windows/Fonts/segoeui.ttf"]
    } else if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/Supplemental/Arial.ttf"]
    } else {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
        ]
    };
    if let Some(path) = candidates.iter().find(|path| Path::new(path).is_file()) {
        return Ok(format!("fontfile='{}'", escape_filter_value(path)?));
    }
    Ok(format!("font='{}'", escape_filter_value(family)?))
}

pub(super) fn escape_filter_value(value: &str) -> MediaResult<String> {
    if value.contains('\0') {
        return Err(MediaError::InvalidInput(
            "filter text cannot contain NUL".to_owned(),
        ));
    }
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            // A typographic apostrophe is visually equivalent and avoids an
            // ambiguous quote token across FFmpeg's two filter parsing layers.
            '\'' => escaped.push('’'),
            ':' => escaped.push_str("\\:"),
            ',' => escaped.push_str("\\,"),
            ';' => escaped.push_str("\\;"),
            '[' => escaped.push_str("\\["),
            ']' => escaped.push_str("\\]"),
            '\n' | '\r' => escaped.push_str("\\n"),
            character => escaped.push(character),
        }
    }
    Ok(escaped)
}
