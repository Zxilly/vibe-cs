use std::{collections::HashMap, ffi::OsString, fmt::Write as _, hash::BuildHasher, path::Path};

use vibe_cs_domain::{EditorKeyframeProperty, EditorSpeedSegment, Project, TrackKind};

use crate::{CommandSpec, MediaError, MediaResult};

use super::{
    audio::{build_audio_filter, source_has_audio},
    encoder::{encoder_quality_args, validated_encoder},
    keyframes::keyframe_expression,
    model::{
        EditorMediaKind, EditorMediaSource, EditorRenderOptions, FilterPlan, PreparedEditorClip,
        PreparedSpeedSection, RenderClip, RenderProject,
    },
    output::temporary_output_path,
    text::build_text_filter,
    validation::{validate_dimensions, validate_editor_clip, validate_editor_media_combination},
    visual::build_visual_filter,
};

/// Builds a complete montage plan with probed duration/audio metadata and an
/// optional software fallback command.
///
/// # Errors
///
/// Returns an error for invalid timing, transitions, text, media, or output.
/// Builds a compositing plan for video, audio, image, text, and overlay tracks.
///
/// # Errors
///
/// Returns an error for invalid timing, range, media, transform, effect,
/// transition, text style, encoder, or output.
pub fn build_project_plan_with_sources<S: BuildHasher>(
    project: &Project,
    assets: &HashMap<String, EditorMediaSource, S>,
    output: &Path,
    options: &EditorRenderOptions,
) -> MediaResult<FilterPlan> {
    project
        .validate()
        .map_err(|error| MediaError::InvalidInput(error.to_string()))?;
    let project = RenderProject::from(project);
    validate_dimensions(project.width, project.height, project.fps)?;
    if !project.duration_seconds.is_finite() || project.duration_seconds <= 0.0 {
        return Err(MediaError::InvalidInput(
            "editor duration must be finite and positive".to_owned(),
        ));
    }
    let (range_start, range_end) = validate_export_range(&project, options)?;
    let duration = range_end - range_start;
    let temporary = temporary_output_path(output)?;
    let primary_encoder = validated_encoder(&options.encoder.primary)?;
    let command = build_editor_command(
        &project,
        assets,
        &temporary,
        options,
        range_start,
        range_end,
        primary_encoder,
    )?;
    let fallback_command = options
        .encoder
        .fallback
        .as_deref()
        .map(validated_encoder)
        .transpose()?
        .map(|fallback| {
            build_editor_command(
                &project,
                assets,
                &temporary,
                options,
                range_start,
                range_end,
                fallback,
            )
        })
        .transpose()?;
    Ok(FilterPlan {
        command,
        fallback_command,
        temporary_output: temporary,
        final_output: output.to_path_buf(),
        duration_seconds: duration,
    })
}

fn validate_export_range(
    project: &RenderProject,
    options: &EditorRenderOptions,
) -> MediaResult<(f64, f64)> {
    let start = options.range_start.unwrap_or(0.0);
    let end = options.range_end.unwrap_or(project.duration_seconds);
    if !start.is_finite()
        || !end.is_finite()
        || start < 0.0
        || end <= start
        || end > project.duration_seconds + 0.001
    {
        return Err(MediaError::InvalidInput(
            "export range must be finite, ordered, and inside the project".to_owned(),
        ));
    }
    Ok((start, end.min(project.duration_seconds)))
}

pub(super) fn prepare_speed_sections(
    clip: &RenderClip,
    local_start: f64,
    local_end: f64,
    fps: u32,
) -> MediaResult<Vec<PreparedSpeedSection>> {
    if let Some(hold) = clip.frame_hold_source_time {
        let frame = 1.0 / f64::from(fps.max(1));
        let source_start = hold.min((clip.source_out - frame).max(clip.source_in));
        return Ok(vec![PreparedSpeedSection {
            source_start,
            source_end: (source_start + frame).min(clip.source_out),
            speed: 1.0,
        }]);
    }
    if clip.speed_segments.is_empty() {
        if clip.reverse {
            return Ok(vec![PreparedSpeedSection {
                source_start: clip.source_out - local_end * clip.speed,
                source_end: clip.source_out - local_start * clip.speed,
                speed: clip.speed,
            }]);
        }
        return Ok(vec![PreparedSpeedSection {
            source_start: clip.source_in + local_start * clip.speed,
            source_end: clip.source_in + local_end * clip.speed,
            speed: clip.speed,
        }]);
    }
    let mut sections = Vec::new();
    for segment in &clip.speed_segments {
        let start = local_start.max(segment.start);
        let end = local_end.min(segment.end);
        if end <= start {
            continue;
        }
        let source_start = clip.source_in + source_offset_at(&clip.speed_segments, start);
        let source_end = source_start + (end - start) * segment.speed;
        sections.push(PreparedSpeedSection {
            source_start,
            source_end,
            speed: segment.speed,
        });
    }
    if sections.is_empty() {
        Err(MediaError::InvalidInput(format!(
            "clip {} speed segments do not cover the rendered range",
            clip.id
        )))
    } else {
        Ok(sections)
    }
}

fn source_offset_at(segments: &[EditorSpeedSegment], time: f64) -> f64 {
    segments.iter().fold(0.0, |offset, segment| {
        if time <= segment.start {
            offset
        } else {
            offset + (time.min(segment.end) - segment.start).max(0.0) * segment.speed
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn build_editor_command<S: BuildHasher>(
    project: &RenderProject,
    assets: &HashMap<String, EditorMediaSource, S>,
    temporary: &Path,
    options: &EditorRenderOptions,
    range_start: f64,
    range_end: f64,
    encoder: &str,
) -> MediaResult<CommandSpec> {
    let duration = range_end - range_start;
    let mut command = CommandSpec::default().args(["-hide_banner", "-nostdin", "-y"]);
    let mut prepared = Vec::new();
    let any_solo = project
        .tracks
        .iter()
        .any(|track| !track.hidden && !track.muted && track.solo);
    let mut next_input = 0_usize;
    let mut tracks = project
        .tracks
        .iter()
        .filter(|track| !track.hidden)
        .collect::<Vec<_>>();
    tracks.sort_by_key(|track| track.order);
    for track in tracks {
        for clip in &track.clips {
            let clip_end = clip.start + clip.duration;
            let intersection_start = clip.start.max(range_start);
            let intersection_end = clip_end.min(range_end);
            if intersection_end <= intersection_start {
                continue;
            }
            validate_editor_clip(clip)?;
            let rendered_duration = intersection_end - intersection_start;
            let local_start = intersection_start - clip.start;
            let local_end = intersection_end - clip.start;
            let speed_sections = prepare_speed_sections(clip, local_start, local_end, project.fps)?;
            let source_end = speed_sections
                .last()
                .map_or(clip.source_in, |section| section.source_end);
            if source_end > clip.source_out + 0.001 {
                return Err(MediaError::InvalidInput(format!(
                    "editor clip {} exceeds its source range",
                    clip.id
                )));
            }
            let source = clip
                .asset_id
                .map(|asset_id| {
                    assets.get(&asset_id.to_string()).ok_or_else(|| {
                        MediaError::InvalidInput(format!("asset {asset_id} has no file"))
                    })
                })
                .transpose()?;
            validate_editor_media_combination(track.kind, clip, source)?;
            if source.is_none() && clip.text.is_none() {
                return Err(MediaError::InvalidInput(format!(
                    "clip {} has neither an asset nor text",
                    clip.id
                )));
            }
            let input_index = if let Some(source) = source {
                if !source.path.is_file() {
                    return Err(MediaError::InvalidInput(format!(
                        "asset source does not exist: {}",
                        source.path.display()
                    )));
                }
                let audio_only_suppressed = (track.kind == TrackKind::Audio
                    || source.kind == EditorMediaKind::Audio)
                    && (track.muted || (any_solo && !track.solo));
                if audio_only_suppressed {
                    None
                } else {
                    if source.kind == EditorMediaKind::Image {
                        if !clip.speed_segments.is_empty() {
                            return Err(MediaError::InvalidInput(format!(
                                "image clip {} cannot use speed segments",
                                clip.id
                            )));
                        }
                        command = command.args([
                            OsString::from("-loop"),
                            OsString::from("1"),
                            OsString::from("-framerate"),
                            OsString::from(project.fps.to_string()),
                            OsString::from("-t"),
                            OsString::from(format!("{:.6}", rendered_duration * clip.speed)),
                        ]);
                    }
                    command = command
                        .args([OsString::from("-i"), source.path.as_os_str().to_os_string()]);
                    let index = next_input;
                    next_input += 1;
                    Some(index)
                }
            } else {
                None
            };
            prepared.push(PreparedEditorClip {
                track_kind: track.kind,
                track_muted: track.muted,
                track_solo: track.solo,
                track_volume: track.volume,
                track_pan: track.pan,
                track_keyframes: &track.keyframes,
                clip,
                source,
                input_index,
                timeline_start: intersection_start - range_start,
                sequence_start: intersection_start,
                duration: rendered_duration,
                local_start,
                speed_sections,
            });
        }
    }
    if prepared.is_empty() {
        return Err(MediaError::InvalidInput(
            "editor range contains no visible clips".to_owned(),
        ));
    }

    command = command.args([
        OsString::from("-f"),
        OsString::from("lavfi"),
        OsString::from("-i"),
        OsString::from(format!(
            "color=c=black:s={}x{}:r={}:d={duration:.6}",
            project.width, project.height, project.fps
        )),
    ]);
    let mut filters = vec![format!("[{next_input}:v]format=rgba[base]")];
    let mut previous_video = "base".to_owned();
    let mut audio_labels = Vec::new();
    for (index, item) in prepared.iter().enumerate() {
        let source = item.source;
        if let (Some(source), Some(input)) = (source, item.input_index) {
            if item.track_kind != TrackKind::Audio && source.kind != EditorMediaKind::Audio {
                let visual_label = format!("visual{index}");
                filters.push(build_visual_filter(project, item, input, &visual_label)?);
                let layer_label = format!("layer{index}");
                let x = keyframe_expression(
                    item.clip,
                    EditorKeyframeProperty::X,
                    &format!("t-{:.6}+{:.6}", item.timeline_start, item.local_start),
                    item.clip.transform.x,
                );
                let y = keyframe_expression(
                    item.clip,
                    EditorKeyframeProperty::Y,
                    &format!("t-{:.6}+{:.6}", item.timeline_start, item.local_start),
                    item.clip.transform.y,
                );
                filters.push(format!(
                    "[{previous_video}][{visual_label}]overlay=x='(W-w)/2+({x})':y='(H-h)/2+({y})':eval=frame:eof_action=pass:shortest=0:format=rgb:enable='between(t,{:.6},{:.6})'[{layer_label}]",
                    item.timeline_start,
                    item.timeline_start + item.duration
                ));
                previous_video = layer_label;
            }
            if source_has_audio(source, item.track_kind)
                && !item.track_muted
                && (!any_solo || item.track_solo)
                && item.clip.frame_hold_source_time.is_none()
            {
                let audio_label = format!("audio{index}");
                filters.push(build_audio_filter(item, input, &audio_label)?);
                audio_labels.push(audio_label);
            }
        }
        if let Some(text) = item.clip.text.as_ref()
            && (item.clip.asset_id.is_none()
                || matches!(item.track_kind, TrackKind::Text | TrackKind::Caption))
        {
            let text_label = format!("text{index}");
            filters.push(build_text_filter(
                &previous_video,
                &text_label,
                item,
                text,
                assets,
            )?);
            previous_video = text_label;
        }
    }
    // Composite in RGB. Overlay's default 4:2:0 output would subsample the
    // colors on each layer before we choose the final matrix and range.
    // The native encoder takes primaries and transfer from the filtered frames.
    // Mixing in RGB drops that metadata even when the inputs are tagged.
    filters.push(format!(
        "[{previous_video}]scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,\
         setparams=range=limited:colorspace=bt709:color_primaries=bt709:color_trc=bt709[outv]"
    ));
    match audio_labels.as_slice() {
        [] => filters.push(format!("anullsrc=r=48000:cl=stereo:d={duration:.6}[outa]")),
        [only] => filters.push(format!(
            "[{only}]apad,atrim=duration={duration:.6},alimiter=limit=0.95[outa]"
        )),
        many => {
            let labels = many.iter().fold(String::new(), |mut labels, item| {
                let _ = write!(labels, "[{item}]");
                labels
            });
            filters.push(format!(
                "{labels}amix=inputs={}:duration=longest:normalize=0:dropout_transition=0,apad,atrim=duration={duration:.6},alimiter=limit=0.95[outa]",
                many.len()
            ));
        }
    }
    command = command.args([
        OsString::from("-filter_complex"),
        OsString::from(filters.join(";")),
        OsString::from("-map"),
        OsString::from("[outv]"),
        OsString::from("-map"),
        OsString::from("[outa]"),
        OsString::from("-c:v"),
        OsString::from(encoder),
        OsString::from("-colorspace"),
        OsString::from("bt709"),
        OsString::from("-color_primaries"),
        OsString::from("bt709"),
        OsString::from("-color_trc"),
        OsString::from("bt709"),
        OsString::from("-color_range"),
        OsString::from("tv"),
    ]);
    command = command.args(encoder_quality_args(encoder, options.quality));
    command = command.args([
        OsString::from("-c:a"),
        OsString::from("aac"),
        OsString::from("-b:a"),
        OsString::from("192k"),
        OsString::from("-t"),
        OsString::from(format!("{duration:.6}")),
        OsString::from("-progress"),
        OsString::from("pipe:1"),
        OsString::from("-stats_period"),
        OsString::from("0.25"),
        OsString::from("-movflags"),
        OsString::from("+faststart"),
        temporary.as_os_str().to_os_string(),
    ]);
    Ok(command)
}
