use std::{ffi::OsStr, path::Path, time::Duration};

use ez_ffmpeg::{FfmpegContext, Input, Output};

use crate::{CommandSpec, MediaError, MediaResult};

#[derive(Debug, Default)]
struct PendingInput {
    format: Option<String>,
    duration_us: Option<i64>,
    loop_image: Option<String>,
    framerate: Option<i32>,
    stream_loop: Option<i32>,
}

impl PendingInput {
    fn is_configured(&self) -> bool {
        self.format.is_some()
            || self.duration_us.is_some()
            || self.loop_image.is_some()
            || self.framerate.is_some()
            || self.stream_loop.is_some()
    }

    fn apply(self, source: String) -> Input {
        let mut input = Input::from(source);
        if let Some(format) = self.format {
            input = input.set_format(format);
        }
        if let Some(duration) = self.duration_us {
            input = input.set_recording_time_us(duration);
        }
        if let Some(value) = self.loop_image {
            input = input.set_format_opt("loop", value);
        }
        if let Some(framerate) = self.framerate {
            // `-framerate` configures the image demuxer; `set_framerate`
            // corresponds to `-r` and would retime its default 25 fps frames.
            input = input.set_format_opt("framerate", framerate.to_string());
        }
        if let Some(count) = self.stream_loop {
            input = input.set_stream_loop(count);
        }
        input
    }
}

#[derive(Default)]
pub(super) struct NativeJob {
    pub(super) inputs: Vec<Input>,
    filter: Option<String>,
    pub(super) maps: Vec<String>,
    video_codec: Option<String>,
    pub(super) audio_codec: Option<String>,
    video_options: Vec<(String, String)>,
    video_bitrate: Option<String>,
    audio_bitrate: Option<String>,
    duration_us: Option<i64>,
    pub(super) disable_video: bool,
    disable_audio: bool,
    movflags: Option<String>,
}

impl NativeJob {
    pub(super) fn from_command(command: &CommandSpec, output: &Path) -> MediaResult<Self> {
        let mut job = Self::default();
        let mut pending = PendingInput::default();
        let mut index = 0_usize;
        while index < command.args.len() {
            let token = command.args[index].to_string_lossy();
            match token.as_ref() {
                "-hide_banner" | "-nostdin" | "-y" => index += 1,
                "-f" => {
                    pending.format = Some(value(command, index + 1, "input format")?);
                    index += 2;
                }
                "-loop" => {
                    pending.loop_image = Some(value(command, index + 1, "input loop")?);
                    index += 2;
                }
                "-framerate" => {
                    pending.framerate = Some(parse_value(command, index + 1, "input frame rate")?);
                    index += 2;
                }
                "-stream_loop" => {
                    pending.stream_loop =
                        Some(parse_value(command, index + 1, "input loop count")?);
                    index += 2;
                }
                "-i" => {
                    let source = value(command, index + 1, "input path")?;
                    job.inputs.push(std::mem::take(&mut pending).apply(source));
                    index += 2;
                }
                "-filter_complex" => {
                    job.filter = Some(value(command, index + 1, "filter graph")?);
                    index += 2;
                }
                "-map" => {
                    job.maps.push(value(command, index + 1, "stream map")?);
                    index += 2;
                }
                "-c:v" => {
                    job.video_codec = Some(value(command, index + 1, "video codec")?);
                    index += 2;
                }
                "-c:a" => {
                    job.audio_codec = Some(value(command, index + 1, "audio codec")?);
                    index += 2;
                }
                "-b:v" => {
                    job.video_bitrate = Some(value(command, index + 1, "video bitrate")?);
                    index += 2;
                }
                "-b:a" => {
                    job.audio_bitrate = Some(value(command, index + 1, "audio bitrate")?);
                    index += 2;
                }
                "-an" => {
                    job.disable_audio = true;
                    index += 1;
                }
                "-vn" => {
                    job.disable_video = true;
                    index += 1;
                }
                "-t" => {
                    let duration = parse_seconds(command, index + 1, "duration")?;
                    if pending.is_configured() {
                        pending.duration_us = Some(duration);
                    } else {
                        job.duration_us = Some(duration);
                    }
                    index += 2;
                }
                "-movflags" => {
                    job.movflags = Some(value(command, index + 1, "movflags")?);
                    index += 2;
                }
                "-crf" | "-global_quality" | "-qp_i" | "-qp_p" | "-quality" | "-rate_control"
                | "-cq:v" | "-qmin" | "-qmax" | "-colorspace" | "-color_primaries"
                | "-color_trc" | "-color_range" => {
                    let key = token
                        .trim_start_matches('-')
                        .trim_end_matches(":v")
                        .to_owned();
                    job.video_options
                        .push((key, value(command, index + 1, "video codec option")?));
                    index += 2;
                }
                "-progress" | "-stats_period" => index += 2,
                _ if index + 1 == command.args.len()
                    && Path::new(OsStr::new(token.as_ref())) == output =>
                {
                    index += 1;
                }
                _ => {
                    return Err(MediaError::InvalidInput(format!(
                        "native renderer does not support generated option: {token}"
                    )));
                }
            }
        }
        if !pending.is_configured() && job.inputs.is_empty() {
            return Err(MediaError::InvalidInput(
                "native render plan has no inputs".to_owned(),
            ));
        }
        Ok(job)
    }

    pub(super) fn into_context(self, output_path: &Path) -> MediaResult<FfmpegContext> {
        let output_path = utf8_path(output_path)?;
        let mut output = Output::from(output_path);
        for map in self.maps {
            output = output.add_stream_map(map);
        }
        if let Some(codec) = self.video_codec {
            output = output.set_video_codec(codec);
        }
        if let Some(codec) = self.audio_codec {
            output = output.set_audio_codec(codec);
        }
        for (key, value) in self.video_options {
            output = output.set_video_codec_opt(key, value);
        }
        if let Some(bitrate) = self.video_bitrate {
            output = output.set_video_bitrate(bitrate);
        }
        if let Some(bitrate) = self.audio_bitrate {
            output = output.set_audio_bitrate(bitrate);
        }
        if let Some(duration) = self.duration_us {
            output = output.set_recording_time_us(duration);
        }
        if self.disable_video {
            output = output.disable_video();
        }
        if self.disable_audio {
            output = output.disable_audio();
        }
        if let Some(flags) = self.movflags {
            output = output.set_format_opt("movflags", flags.trim_start_matches('+'));
        }

        let mut builder = FfmpegContext::builder().inputs(self.inputs);
        if let Some(filter) = self.filter {
            builder = builder.filter_desc(filter);
        }
        builder
            .output(output)
            .build()
            .map_err(|error| MediaError::NativeFfmpeg(error.to_string()))
    }
}

fn value(command: &CommandSpec, index: usize, name: &str) -> MediaResult<String> {
    command
        .args
        .get(index)
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| MediaError::InvalidInput(format!("native render plan is missing {name}")))
}

fn parse_value<T>(command: &CommandSpec, index: usize, name: &str) -> MediaResult<T>
where
    T: std::str::FromStr,
{
    value(command, index, name)?
        .parse()
        .map_err(|_| MediaError::InvalidInput(format!("native render plan has invalid {name}")))
}

fn parse_seconds(command: &CommandSpec, index: usize, name: &str) -> MediaResult<i64> {
    let seconds: f64 = parse_value(command, index, name)?;
    if !seconds.is_finite() || !(0.0..=86_400.0).contains(&seconds) {
        return Err(MediaError::InvalidInput(format!(
            "native render plan has invalid {name}"
        )));
    }
    i64::try_from(Duration::from_secs_f64(seconds).as_micros())
        .map_err(|_| MediaError::InvalidInput(format!("native render plan has invalid {name}")))
}

fn utf8_path(path: &Path) -> MediaResult<String> {
    path.to_str().map(ToOwned::to_owned).ok_or_else(|| {
        MediaError::InvalidInput(format!("media path is not UTF-8: {}", path.display()))
    })
}
