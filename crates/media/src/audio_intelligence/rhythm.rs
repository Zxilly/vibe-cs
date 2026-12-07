use std::cmp::Ordering;

use vibe_cs_domain::{AudioBeat, AudioOnset};

use super::{HOP_SIZE, MAXIMUM_TEMPO_BPM, MINIMUM_TEMPO_BPM};

pub(super) fn detect_onsets(flux: &[f32], sample_rate: u32) -> Vec<AudioOnset> {
    let minimum_gap = ((0.08 * f64::from(sample_rate) / HOP_SIZE as f64).round() as usize).max(1);
    let mut result: Vec<AudioOnset> = Vec::new();
    let radius = 8;
    let mut last_position = None;
    for position in 1..flux.len().saturating_sub(1) {
        let start = position.saturating_sub(radius);
        let end = (position + radius + 1).min(flux.len());
        let local = &flux[start..end];
        let mean = local.iter().sum::<f32>() / local.len() as f32;
        let deviation = (local
            .iter()
            .map(|value| (*value - mean).powi(2))
            .sum::<f32>()
            / local.len() as f32)
            .sqrt();
        let value = flux[position];
        if value < 0.05
            || value < mean + deviation * 0.65
            || value < flux[position - 1]
            || value <= flux[position + 1]
        {
            continue;
        }
        if last_position.is_some_and(|last| position - last < minimum_gap) {
            if let Some(last) = result.last_mut()
                && value > last.strength
            {
                last.time_seconds = position as f64 * HOP_SIZE as f64 / f64::from(sample_rate);
                last.strength = value;
                last_position = Some(position);
            }
            continue;
        }
        result.push(AudioOnset {
            time_seconds: position as f64 * HOP_SIZE as f64 / f64::from(sample_rate),
            strength: value,
        });
        last_position = Some(position);
    }
    result
}

pub(super) fn estimate_tempo(
    flux: &[f32],
    onset_count: usize,
    sample_rate: u32,
) -> (Option<f64>, f32) {
    if onset_count < 4 || flux.len() < 32 {
        return (None, 0.0);
    }
    let frames_per_second = f64::from(sample_rate) / HOP_SIZE as f64;
    let minimum_lag = (frames_per_second * 60.0 / MAXIMUM_TEMPO_BPM).floor() as usize;
    let maximum_lag = (frames_per_second * 60.0 / MINIMUM_TEMPO_BPM).ceil() as usize;
    let scores = (minimum_lag..=maximum_lag)
        .map(|lag| autocorrelation(flux, lag))
        .collect::<Vec<_>>();
    let Some((relative_lag, best_score)) =
        scores.iter().copied().enumerate().max_by(|left, right| {
            let weighted = |(relative, score): &(usize, f32)| {
                let lag = minimum_lag + *relative;
                let bpm = 60.0 * frames_per_second / lag as f64;
                let octave_distance = (bpm / 120.0).log2();
                let prior = (-0.5 * (octave_distance / 0.75).powi(2)).exp();
                f64::from(*score) * (0.5 + 0.5 * prior)
            };
            weighted(left)
                .partial_cmp(&weighted(right))
                .unwrap_or(Ordering::Equal)
        })
    else {
        return (None, 0.0);
    };
    let lag = minimum_lag + relative_lag;
    let previous = relative_lag
        .checked_sub(1)
        .and_then(|index| scores.get(index))
        .copied()
        .unwrap_or(best_score);
    let next = scores.get(relative_lag + 1).copied().unwrap_or(best_score);
    let denominator = previous - 2.0 * best_score + next;
    let adjustment = if denominator.abs() > f32::EPSILON {
        (0.5 * (previous - next) / denominator).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let refined_lag = lag as f64 + f64::from(adjustment);
    let bpm = 60.0 * frames_per_second / refined_lag;
    let density_confidence = (onset_count as f32 / 12.0).min(1.0);
    let confidence = (best_score * density_confidence).clamp(0.0, 1.0);
    if confidence < 0.08 {
        (None, confidence)
    } else {
        (Some(bpm), confidence)
    }
}

fn autocorrelation(values: &[f32], lag: usize) -> f32 {
    if lag == 0 || lag >= values.len() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut left_energy = 0.0_f64;
    let mut right_energy = 0.0_f64;
    for index in lag..values.len() {
        let left = f64::from(values[index]);
        let right = f64::from(values[index - lag]);
        dot += left * right;
        left_energy += left * left;
        right_energy += right * right;
    }
    let norm = (left_energy * right_energy).sqrt();
    if norm <= f64::EPSILON {
        0.0
    } else {
        (dot / norm).clamp(0.0, 1.0) as f32
    }
}

pub(super) fn build_beat_grid(
    flux: &[f32],
    onsets: &[AudioOnset],
    bpm: f64,
    duration_seconds: f64,
    sample_rate: u32,
) -> Vec<AudioBeat> {
    if onsets.is_empty() {
        return Vec::new();
    }
    let period = 60.0 / bpm;
    let candidates = onsets.iter().take(128);
    let phase = candidates
        .map(|candidate| {
            let phase = candidate.time_seconds.rem_euclid(period);
            let score = onsets
                .iter()
                .map(|onset| {
                    let raw = (onset.time_seconds - phase).rem_euclid(period);
                    let distance = raw.min(period - raw);
                    f64::from(onset.strength) * (-0.5 * (distance / (period * 0.12)).powi(2)).exp()
                })
                .sum::<f64>();
            (phase, score)
        })
        .max_by(|left, right| left.1.partial_cmp(&right.1).unwrap_or(Ordering::Equal))
        .map_or(0.0, |candidate| candidate.0);
    let mut time = phase;
    while time - period >= 0.0 {
        time -= period;
    }
    let hop_seconds = HOP_SIZE as f64 / f64::from(sample_rate);
    let mut beats = Vec::new();
    while time <= duration_seconds + f64::EPSILON {
        let frame = (time / hop_seconds).round() as usize;
        let strength = flux.get(frame).copied().unwrap_or(0.0);
        let index = beats.len();
        beats.push(AudioBeat {
            index,
            time_seconds: time,
            strength,
            phrase_position: u8::try_from(index % 4 + 1).expect("phrase position is bounded"),
        });
        time += period;
    }
    beats
}

pub(super) fn retain_strongest_chronological(onsets: &mut Vec<AudioOnset>, maximum: usize) {
    onsets.sort_by(|left, right| {
        right
            .strength
            .partial_cmp(&left.strength)
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                left.time_seconds
                    .partial_cmp(&right.time_seconds)
                    .unwrap_or(Ordering::Equal)
            })
    });
    onsets.truncate(maximum);
    onsets.sort_by(|left, right| {
        left.time_seconds
            .partial_cmp(&right.time_seconds)
            .unwrap_or(Ordering::Equal)
    });
}
