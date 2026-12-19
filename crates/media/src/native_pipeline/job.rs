use std::{path::Path, time::Duration};

use ez_ffmpeg::{FfmpegContext, Input, Output};

use crate::{MediaError, MediaResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeInput {
    pub source: String,
    pub format: Option<String>,
    pub duration_us: Option<i64>,
    pub loop_image: bool,
    pub framerate: Option<u32>,
}

impl NativeInput {
    pub(crate) fn file(path: &Path) -> MediaResult<Self> {
        Ok(Self {
            source: utf8_path(path)?,
            format: None,
            duration_us: None,
            loop_image: false,
            framerate: None,
        })
    }

    pub(crate) fn image(path: &Path, framerate: u32, duration_seconds: f64) -> MediaResult<Self> {
        Ok(Self {
            source: utf8_path(path)?,
            format: None,
            duration_us: Some(seconds_to_us(duration_seconds, "image duration")?),
            loop_image: true,
            framerate: Some(framerate),
        })
    }

    pub(crate) fn lavfi(source: String) -> Self {
        Self {
            source,
            format: Some("lavfi".to_owned()),
            duration_us: None,
            loop_image: false,
            framerate: None,
        }
    }

    fn into_ffmpeg_input(self) -> Input {
        let mut input = Input::from(self.source);
        if let Some(format) = self.format {
            input = input.set_format(format);
        }
        if let Some(duration) = self.duration_us {
            input = input.set_recording_time_us(duration);
        }
        if self.loop_image {
            input = input.set_format_opt("loop", "1");
        }
        if let Some(framerate) = self.framerate {
            // `-framerate` configures the image demuxer; `set_framerate`
            // corresponds to `-r` and would retime its default 25 fps frames.
            input = input.set_format_opt("framerate", framerate.to_string());
        }
        input
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeJob {
    pub inputs: Vec<NativeInput>,
    pub filter: Option<String>,
    pub maps: Vec<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub video_options: Vec<(String, String)>,
    pub audio_bitrate: Option<String>,
    pub duration_us: Option<i64>,
    pub disable_video: bool,
    pub disable_audio: bool,
    pub faststart: bool,
}

impl NativeJob {
    pub(super) fn into_context(self, output_path: &Path) -> MediaResult<FfmpegContext> {
        if self.inputs.is_empty() {
            return Err(MediaError::InvalidInput(
                "native render plan has no inputs".to_owned(),
            ));
        }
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
        if self.faststart {
            output = output.set_format_opt("movflags", "faststart");
        }

        let inputs = self
            .inputs
            .into_iter()
            .map(NativeInput::into_ffmpeg_input)
            .collect::<Vec<_>>();
        let mut builder = FfmpegContext::builder().inputs(inputs);
        if let Some(filter) = self.filter {
            builder = builder.filter_desc(filter);
        }
        builder
            .output(output)
            .build()
            .map_err(|error| MediaError::NativeFfmpeg(error.to_string()))
    }
}

pub(crate) fn seconds_to_us(seconds: f64, name: &str) -> MediaResult<i64> {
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
