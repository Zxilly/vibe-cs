#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

mod alignment;
mod decode;
mod rhythm;
mod spectral;
mod structure;
#[cfg(test)]
mod tests;

use std::{f32::consts::PI, path::Path};

use ffmpeg_next as ffmpeg;
use rustfft::{FftPlanner, num_complex::Complex32};
use vibe_cs_domain::{AudioAnalysis, AudioAnalysisOptions};

use crate::{MediaError, MediaResult, ProcessCancellation};

use self::{
    decode::{Downsampler, drain_audio_frames},
    rhythm::{build_beat_grid, detect_onsets, estimate_tempo, retain_strongest_chronological},
    spectral::{build_spectral_map, normalize, spectral_bands, spectral_frame_features},
    structure::{build_energy_curve, build_rhythm_diagnostics, build_sections},
};

pub use self::alignment::plan_clip_alignment;

const FRAME_SIZE: usize = 1_024;
const HOP_SIZE: usize = 256;
const MINIMUM_TEMPO_BPM: f64 = 60.0;
const MAXIMUM_TEMPO_BPM: f64 = 200.0;
const MAXIMUM_ANALYSIS_SAMPLES: usize = 24_000_000;
const MAXIMUM_ALIGNMENT_BEATS: usize = 8_192;
const MAXIMUM_ALIGNMENT_CLIPS: usize = 1_024;
const MAXIMUM_TIMELINE_SECONDS: f64 = 24.0 * 60.0 * 60.0;
const SPECTRAL_MAP_POINTS: usize = 64;
const SPECTRAL_BAND_CAPACITY: usize = 6;
const SPECTRAL_FLOOR_DB: f32 = -80.0;
const MAXIMUM_CUT_POINTS: usize = 64;
const MAXIMUM_SILENCE_REGIONS: usize = 32;

/// Decodes an audio stream through linked libav libraries and performs bounded,
/// deterministic rhythm and energy analysis locally.
///
/// # Errors
///
/// Returns an error when options are invalid, the input has no decodable audio,
/// analysis limits are exceeded, or cancellation is requested.
pub fn analyze_native_audio(
    media: &Path,
    options: AudioAnalysisOptions,
    cancellation: &ProcessCancellation,
) -> MediaResult<AudioAnalysis> {
    validate_analysis_options(options)?;
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    crate::native_ffmpeg_info()?;
    if !media.is_file() {
        return Err(MediaError::InvalidInput(format!(
            "media file does not exist: {}",
            media.display()
        )));
    }

    let interrupt = cancellation.clone();
    let mut input = ffmpeg::format::input_with_interrupt(media, move || interrupt.is_cancelled())
        .map_err(native_error)?;
    let declared_duration = input.duration();
    if declared_duration > 0 {
        let seconds = declared_duration as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE);
        if seconds > options.maximum_duration_seconds {
            return Err(MediaError::InvalidInput(format!(
                "audio duration {seconds:.1}s exceeds the {:.1}s analysis limit",
                options.maximum_duration_seconds
            )));
        }
    }
    let stream = input
        .streams()
        .best(ffmpeg::media::Type::Audio)
        .ok_or_else(|| MediaError::InvalidInput("media has no audio stream".to_owned()))?;
    let stream_index = stream.index();
    let context = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        .map_err(native_error)?;
    let mut decoder = context.decoder().audio().map_err(native_error)?;
    let input_rate = decoder.rate();
    if input_rate == 0 {
        return Err(MediaError::NativeFfmpeg(
            "decoded audio stream has no sample rate".to_owned(),
        ));
    }
    let analysis_rate = input_rate.min(options.sample_rate);
    let duration_sample_limit = duration_sample_limit(options, analysis_rate)?;
    let mut downsampler = Downsampler::new(input_rate, analysis_rate, duration_sample_limit);

    for (packet_stream, packet) in input.packets() {
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        if packet_stream.index() != stream_index {
            continue;
        }
        decoder.send_packet(&packet).map_err(native_error)?;
        drain_audio_frames(&mut decoder, &mut downsampler, cancellation)?;
    }
    decoder.send_eof().map_err(native_error)?;
    drain_audio_frames(&mut decoder, &mut downsampler, cancellation)?;
    let samples = downsampler.finish()?;
    analyze_samples(&samples, analysis_rate, options, cancellation)
}

fn validate_analysis_options(options: AudioAnalysisOptions) -> MediaResult<()> {
    if !(4_000..=48_000).contains(&options.sample_rate)
        || !options.maximum_duration_seconds.is_finite()
        || !(1.0..=3_600.0).contains(&options.maximum_duration_seconds)
        || !(1..=8_192).contains(&options.maximum_beats)
        || !(1..=8_192).contains(&options.maximum_onsets)
        || !(16..=2_048).contains(&options.energy_points)
        || !(1..=64).contains(&options.maximum_sections)
    {
        return Err(MediaError::InvalidInput(
            "invalid or unbounded audio analysis options".to_owned(),
        ));
    }
    Ok(())
}

fn duration_sample_limit(options: AudioAnalysisOptions, sample_rate: u32) -> MediaResult<usize> {
    let requested = (options.maximum_duration_seconds * f64::from(sample_rate)).ceil() as usize;
    if requested > MAXIMUM_ANALYSIS_SAMPLES {
        return Err(MediaError::InvalidInput(format!(
            "analysis settings require {requested} samples; maximum is {MAXIMUM_ANALYSIS_SAMPLES}"
        )));
    }
    Ok(requested)
}

fn analyze_samples(
    samples: &[f32],
    sample_rate: u32,
    options: AudioAnalysisOptions,
    cancellation: &ProcessCancellation,
) -> MediaResult<AudioAnalysis> {
    let frame_count = 1 + (samples.len() - FRAME_SIZE) / HOP_SIZE;
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FRAME_SIZE);
    let mut previous = vec![0.0_f32; FRAME_SIZE / 2 + 1];
    let mut flux = Vec::with_capacity(frame_count);
    let mut frame_rms = Vec::with_capacity(frame_count);
    let mut frame_peaks = Vec::with_capacity(frame_count);
    let spectral_bands = spectral_bands(sample_rate);
    let mut frame_band_powers = Vec::with_capacity(frame_count);
    let mut frame_centroids = Vec::with_capacity(frame_count);
    let mut frame_rolloffs = Vec::with_capacity(frame_count);
    let hann = (0..FRAME_SIZE)
        .map(|index| 0.5 - 0.5 * (2.0 * PI * index as f32 / (FRAME_SIZE - 1) as f32).cos())
        .collect::<Vec<_>>();
    let mut spectrum = vec![Complex32::new(0.0, 0.0); FRAME_SIZE];
    let mut powers = vec![0.0_f32; FRAME_SIZE / 2 + 1];

    for start in (0..=samples.len() - FRAME_SIZE).step_by(HOP_SIZE) {
        if flux.len().is_multiple_of(128) && cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let frame = &samples[start..start + FRAME_SIZE];
        let mut square_sum = 0.0_f64;
        let mut peak = 0.0_f32;
        for (index, sample) in frame.iter().copied().enumerate() {
            square_sum += f64::from(sample) * f64::from(sample);
            peak = peak.max(sample.abs());
            spectrum[index] = Complex32::new(sample * hann[index], 0.0);
        }
        fft.process(&mut spectrum);
        let mut frame_flux = 0.0_f32;
        for (bin, value) in spectrum[..=FRAME_SIZE / 2].iter().enumerate() {
            let magnitude = value.norm().ln_1p();
            frame_flux += (magnitude - previous[bin]).max(0.0);
            previous[bin] = magnitude;
            powers[bin] = value.norm_sqr();
        }
        let (band_powers, centroid, rolloff) =
            spectral_frame_features(&powers, sample_rate, &spectral_bands);
        flux.push(frame_flux);
        frame_rms.push((square_sum / FRAME_SIZE as f64).sqrt() as f32);
        frame_peaks.push(peak.clamp(0.0, 1.0));
        frame_band_powers.push(band_powers);
        frame_centroids.push(centroid);
        frame_rolloffs.push(rolloff);
    }

    normalize(&mut flux);
    let duration_seconds = samples.len() as f64 / f64::from(sample_rate);
    let mut limitations = vec![
        "Tempo is a single global 60–200 BPM estimate; expressive tempo changes are not modeled."
            .to_owned(),
        "Phrase positions assume four beats and are not downbeat classification.".to_owned(),
        "Section names are energy-change heuristics, not semantic music labels.".to_owned(),
    ];
    let all_onsets = detect_onsets(&flux, sample_rate);
    let (bpm, tempo_confidence) = estimate_tempo(&flux, all_onsets.len(), sample_rate);
    if bpm.is_none() {
        limitations.push(
            "No stable global tempo passed the confidence floor; the beat grid is empty."
                .to_owned(),
        );
    }
    let mut beats = bpm.map_or_else(Vec::new, |tempo| {
        build_beat_grid(&flux, &all_onsets, tempo, duration_seconds, sample_rate)
    });
    let mut onsets = all_onsets;
    if beats.len() > options.maximum_beats {
        beats.truncate(options.maximum_beats);
        limitations.push(format!(
            "Beat grid was truncated to {} points by the requested output bound.",
            options.maximum_beats
        ));
    }
    if onsets.len() > options.maximum_onsets {
        retain_strongest_chronological(&mut onsets, options.maximum_onsets);
        limitations.push(format!(
            "Onsets were reduced to the {} strongest points by the requested output bound.",
            options.maximum_onsets
        ));
    }
    let energy = build_energy_curve(&frame_rms, &frame_peaks, sample_rate, options.energy_points);
    let sections = build_sections(&energy, duration_seconds, options.maximum_sections);
    let spectral_map = build_spectral_map(
        spectral_bands,
        &frame_band_powers,
        &frame_centroids,
        &frame_rolloffs,
        &flux,
        sample_rate,
    );
    let rhythm_diagnostics =
        build_rhythm_diagnostics(&onsets, &beats, &sections, &energy, duration_seconds);
    Ok(AudioAnalysis {
        duration_seconds,
        analysis_sample_rate: sample_rate,
        bpm,
        tempo_confidence,
        beats,
        onsets,
        energy,
        sections,
        spectral_map,
        rhythm_diagnostics,
        limitations,
    })
}

fn native_error(error: ffmpeg::Error) -> MediaError {
    MediaError::NativeFfmpeg(error.to_string())
}
