use std::{ffi::OsString, fmt::Write as _, path::Path};

use crate::{CommandSpec, MediaError, MediaResult};

use super::{
    encoder::{encoder_quality_args, validated_encoder},
    model::{FilterPlan, SingleInputTranscodeOptions},
    output::temporary_output_path,
    text::{escape_filter_value, ffmpeg_color, font_filter_option},
    validation::{validate_dimensions, validate_finite_range, validate_text_length},
};

/// Builds a shell-free audio-only extraction plan. The result is transcoded
/// to AAC so browser recordings and game captures with different codecs can
/// be placed on a common editor audio track.
///
/// # Errors
///
/// Returns an error for a missing input, invalid duration, unsafe output, or
/// a non-M4A output extension.
pub fn build_audio_extraction_plan(
    source: &Path,
    output: &Path,
    duration_seconds: f64,
) -> MediaResult<FilterPlan> {
    if !source.is_file() {
        return Err(MediaError::InvalidInput(format!(
            "audio extraction source does not exist: {}",
            source.display()
        )));
    }
    validate_finite_range(duration_seconds, 0.01, 86_400.0, "input duration")?;
    if !output
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("m4a"))
    {
        return Err(MediaError::InvalidInput(
            "extracted audio output must use the .m4a extension".to_owned(),
        ));
    }
    let temporary = temporary_output_path(output)?;
    let command = CommandSpec::default().args([
        OsString::from("-hide_banner"),
        OsString::from("-nostdin"),
        OsString::from("-y"),
        OsString::from("-i"),
        source.as_os_str().to_os_string(),
        OsString::from("-map"),
        OsString::from("0:a:0"),
        OsString::from("-vn"),
        OsString::from("-c:a"),
        OsString::from("aac"),
        OsString::from("-b:a"),
        OsString::from("192k"),
        OsString::from("-progress"),
        OsString::from("pipe:1"),
        OsString::from("-stats_period"),
        OsString::from("0.25"),
        temporary.as_os_str().to_os_string(),
    ]);
    Ok(FilterPlan {
        command,
        fallback_command: None,
        temporary_output: temporary,
        final_output: output.to_path_buf(),
        duration_seconds,
    })
}

/// Builds a reusable one-input transcode plan for recording post-processing.
/// It supports bounded fades and timed, escaped text markers without invoking
/// a shell. The caller should use a distinct output path and can atomically
/// swap the completed file after this plan publishes it.
///
/// # Errors
///
/// Returns an error for invalid source/output paths, dimensions, timing,
/// overlays, colors, or encoders.
pub fn build_single_input_transcode_plan(
    source: &Path,
    output: &Path,
    options: &SingleInputTranscodeOptions,
) -> MediaResult<FilterPlan> {
    if !source.is_file() {
        return Err(MediaError::InvalidInput(format!(
            "input source does not exist: {}",
            source.display()
        )));
    }
    validate_dimensions(options.width, options.height, options.fps)?;
    validate_finite_range(options.duration_seconds, 0.01, 86_400.0, "input duration")?;
    for (value, name) in [
        (options.fade_in_seconds, "fade-in duration"),
        (options.fade_out_seconds, "fade-out duration"),
    ] {
        validate_finite_range(value, 0.0, options.duration_seconds, name)?;
    }
    let temporary = temporary_output_path(output)?;
    let primary = build_single_input_command(
        source,
        &temporary,
        options,
        validated_encoder(&options.encoder.primary)?,
    )?;
    let fallback_command = options
        .encoder
        .fallback
        .as_deref()
        .map(validated_encoder)
        .transpose()?
        .map(|encoder| build_single_input_command(source, &temporary, options, encoder))
        .transpose()?;
    Ok(FilterPlan {
        command: primary,
        fallback_command,
        temporary_output: temporary,
        final_output: output.to_path_buf(),
        duration_seconds: options.duration_seconds,
    })
}

fn build_single_input_command(
    source: &Path,
    temporary: &Path,
    options: &SingleInputTranscodeOptions,
    encoder: &str,
) -> MediaResult<CommandSpec> {
    let mut video = format!(
        "[0:v:0]trim=duration={:.6},setpts=PTS-STARTPTS,scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={},format=yuv420p",
        options.duration_seconds,
        options.width,
        options.height,
        options.width,
        options.height,
        options.fps
    );
    if options.fade_in_seconds > 0.0 {
        let _ = write!(video, ",fade=t=in:st=0:d={:.6}", options.fade_in_seconds);
    }
    if options.fade_out_seconds > 0.0 {
        let start = options.duration_seconds - options.fade_out_seconds;
        let _ = write!(
            video,
            ",fade=t=out:st={start:.6}:d={:.6}",
            options.fade_out_seconds
        );
    }
    for overlay in &options.overlays {
        if !overlay.start_seconds.is_finite()
            || !overlay.end_seconds.is_finite()
            || overlay.start_seconds < 0.0
            || overlay.end_seconds <= overlay.start_seconds
            || overlay.end_seconds > options.duration_seconds + 0.001
            || !overlay.x.is_finite()
            || !overlay.y.is_finite()
        {
            return Err(MediaError::InvalidInput(
                "timed overlay has an invalid range or position".to_owned(),
            ));
        }
        validate_text_length(overlay.text.trim(), 500, "overlay text")?;
        validate_finite_range(overlay.font_size, 6.0, 256.0, "overlay font size")?;
        let text = escape_filter_value(&overlay.text)?;
        let color = ffmpeg_color(&overlay.color)?;
        let font = font_filter_option("Arial", None)?;
        let _ = write!(
            video,
            ",drawtext={font}:text='{text}':expansion=none:fontsize={:.4}:fontcolor={color}:x={:.4}:y={:.4}",
            overlay.font_size, overlay.x, overlay.y
        );
        if let Some(background) = overlay.background.as_deref() {
            let background = ffmpeg_color(background)?;
            let _ = write!(video, ":box=1:boxcolor={background}@0.7:boxborderw=10");
        }
        let _ = write!(
            video,
            ":enable='between(t,{:.6},{:.6})'",
            overlay.start_seconds, overlay.end_seconds
        );
    }
    video.push_str("[outv]");
    let mut command = CommandSpec::default().args([
        OsString::from("-hide_banner"),
        OsString::from("-nostdin"),
        OsString::from("-y"),
        OsString::from("-i"),
        source.as_os_str().to_os_string(),
        OsString::from("-filter_complex"),
        OsString::from(video),
        OsString::from("-map"),
        OsString::from("[outv]"),
    ]);
    if options.has_audio {
        command = command.args([
            OsString::from("-map"),
            OsString::from("0:a:0"),
            OsString::from("-c:a"),
            OsString::from("aac"),
            OsString::from("-b:a"),
            OsString::from("192k"),
        ]);
    } else {
        command = command.arg("-an");
    }
    command = command.args([OsString::from("-c:v"), OsString::from(encoder)]);
    command = command.args(encoder_quality_args(encoder, options.quality));
    command = command.args([
        OsString::from("-t"),
        OsString::from(format!("{:.6}", options.duration_seconds)),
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
