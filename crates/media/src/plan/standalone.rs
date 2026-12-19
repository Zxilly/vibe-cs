use std::path::Path;

use crate::{MediaError, MediaResult, NativeInput, NativeJob, native_pipeline::job::seconds_to_us};

use super::{
    encoder::{encoder_quality_options, validated_encoder},
    model::{FilterPlan, SingleInputTranscodeOptions},
    output::temporary_output_path,
    validation::{validate_dimensions, validate_finite_range},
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
    let job = NativeJob {
        inputs: vec![NativeInput::file(source)?],
        filter: None,
        maps: vec!["0:a:0".to_owned()],
        video_codec: None,
        audio_codec: Some("aac".to_owned()),
        video_options: Vec::new(),
        audio_bitrate: Some("192k".to_owned()),
        duration_us: None,
        disable_video: true,
        disable_audio: false,
        faststart: false,
    };
    Ok(FilterPlan {
        job,
        fallback_job: None,
        temporary_output: temporary,
        final_output: output.to_path_buf(),
        duration_seconds,
    })
}

/// Builds a reusable one-input transcode plan for editing proxy generation
/// without invoking a shell.
///
/// # Errors
///
/// Returns an error for invalid source/output paths, dimensions, timing,
/// or encoders.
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
    let temporary = temporary_output_path(output)?;
    let primary = build_single_input_job(
        source,
        options,
        validated_encoder(&options.encoder.primary)?,
    )?;
    let fallback_job = options
        .encoder
        .fallback
        .as_deref()
        .map(validated_encoder)
        .transpose()?
        .map(|encoder| build_single_input_job(source, options, encoder))
        .transpose()?;
    Ok(FilterPlan {
        job: primary,
        fallback_job,
        temporary_output: temporary,
        final_output: output.to_path_buf(),
        duration_seconds: options.duration_seconds,
    })
}

fn build_single_input_job(
    source: &Path,
    options: &SingleInputTranscodeOptions,
    encoder: &str,
) -> MediaResult<NativeJob> {
    let video = format!(
        "[0:v:0]trim=duration={:.6},setpts=PTS-STARTPTS,scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={},format=yuv420p[outv]",
        options.duration_seconds,
        options.width,
        options.height,
        options.width,
        options.height,
        options.fps
    );
    let mut maps = vec!["[outv]".to_owned()];
    let (audio_codec, audio_bitrate, disable_audio) = if options.has_audio {
        maps.push("0:a:0".to_owned());
        (Some("aac".to_owned()), Some("192k".to_owned()), false)
    } else {
        (None, None, true)
    };
    Ok(NativeJob {
        inputs: vec![NativeInput::file(source)?],
        filter: Some(video),
        maps,
        video_codec: Some(encoder.to_owned()),
        audio_codec,
        video_options: encoder_quality_options(encoder, options.quality),
        audio_bitrate,
        duration_us: Some(seconds_to_us(options.duration_seconds, "duration")?),
        disable_video: false,
        disable_audio,
        faststart: true,
    })
}
