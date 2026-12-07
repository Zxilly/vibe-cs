use ffmpeg_next as ffmpeg;

use crate::{MediaError, MediaResult, ProcessCancellation, audio_frame::planar_channel_data};

use super::FRAME_SIZE;

pub(super) struct Downsampler {
    input_rate: u32,
    output_rate: u32,
    phase: u64,
    sum: f64,
    count: u32,
    maximum_samples: usize,
    samples: Vec<f32>,
}

impl Downsampler {
    pub(super) fn new(input_rate: u32, output_rate: u32, maximum_samples: usize) -> Self {
        Self {
            input_rate,
            output_rate,
            phase: 0,
            sum: 0.0,
            count: 0,
            maximum_samples,
            samples: Vec::with_capacity(maximum_samples.min(1_000_000)),
        }
    }

    fn push(&mut self, sample: f32) -> MediaResult<()> {
        self.sum += f64::from(sample);
        self.count = self.count.saturating_add(1);
        self.phase = self.phase.saturating_add(u64::from(self.output_rate));
        if self.phase >= u64::from(self.input_rate) {
            self.phase -= u64::from(self.input_rate);
            if self.samples.len() >= self.maximum_samples {
                return Err(MediaError::OutputLimit {
                    limit: self.maximum_samples.saturating_mul(size_of::<f32>()),
                });
            }
            self.samples.push((self.sum / f64::from(self.count)) as f32);
            self.sum = 0.0;
            self.count = 0;
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> MediaResult<Vec<f32>> {
        if self.count > 0 {
            if self.samples.len() >= self.maximum_samples {
                return Err(MediaError::OutputLimit {
                    limit: self.maximum_samples.saturating_mul(size_of::<f32>()),
                });
            }
            self.samples.push((self.sum / f64::from(self.count)) as f32);
        }
        if self.samples.len() < FRAME_SIZE {
            return Err(MediaError::InvalidInput(
                "audio is too short for rhythm analysis".to_owned(),
            ));
        }
        Ok(self.samples)
    }
}

pub(super) fn drain_audio_frames(
    decoder: &mut ffmpeg::codec::decoder::Audio,
    downsampler: &mut Downsampler,
    cancellation: &ProcessCancellation,
) -> MediaResult<()> {
    let mut frame = ffmpeg::frame::Audio::empty();
    while decoder.receive_frame(&mut frame).is_ok() {
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        append_mono_frame(&frame, downsampler)?;
    }
    Ok(())
}

fn append_mono_frame(frame: &ffmpeg::frame::Audio, output: &mut Downsampler) -> MediaResult<()> {
    let channels = usize::from(frame.channels());
    if channels == 0 || frame.samples() == 0 {
        return Ok(());
    }
    let format = frame.format();
    if format.bytes() == 0 {
        return Err(MediaError::NativeFfmpeg(
            "decoded audio frame has an unsupported sample format".to_owned(),
        ));
    }
    for sample_index in 0..frame.samples() {
        let mut mono = 0.0_f32;
        for channel in 0..channels {
            let (data, index) = if format.is_planar() {
                (planar_channel_data(frame, channel)?, sample_index)
            } else {
                (
                    frame.data(0),
                    sample_index
                        .saturating_mul(channels)
                        .saturating_add(channel),
                )
            };
            mono += decode_sample(format, data, index)?;
        }
        output.push((mono / f32::from(frame.channels())).clamp(-1.0, 1.0))?;
    }
    Ok(())
}

fn decode_sample(format: ffmpeg::format::Sample, data: &[u8], index: usize) -> MediaResult<f32> {
    let width = format.bytes();
    let start = index
        .checked_mul(width)
        .ok_or_else(|| MediaError::NativeFfmpeg("audio sample offset overflow".to_owned()))?;
    let bytes = data
        .get(start..start.saturating_add(width))
        .ok_or_else(|| MediaError::NativeFfmpeg("truncated decoded audio frame".to_owned()))?;
    let value = match format {
        ffmpeg::format::Sample::U8(_) => (f32::from(bytes[0]) - 128.0) / 128.0,
        ffmpeg::format::Sample::I16(_) => {
            f32::from(i16::from_ne_bytes(bytes.try_into().expect("two bytes")))
                / f32::from(i16::MAX)
        }
        ffmpeg::format::Sample::I32(_) => {
            i32::from_ne_bytes(bytes.try_into().expect("four bytes")) as f32 / i32::MAX as f32
        }
        ffmpeg::format::Sample::I64(_) => {
            (i64::from_ne_bytes(bytes.try_into().expect("eight bytes")) as f64 / i64::MAX as f64)
                as f32
        }
        ffmpeg::format::Sample::F32(_) => f32::from_ne_bytes(bytes.try_into().expect("four bytes")),
        ffmpeg::format::Sample::F64(_) => {
            f64::from_ne_bytes(bytes.try_into().expect("eight bytes")) as f32
        }
        ffmpeg::format::Sample::None => {
            return Err(MediaError::NativeFfmpeg(
                "decoded audio frame has no sample format".to_owned(),
            ));
        }
    };
    Ok(if value.is_finite() { value } else { 0.0 })
}
