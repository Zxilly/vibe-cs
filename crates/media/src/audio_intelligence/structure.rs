use std::cmp::Ordering;

use vibe_cs_domain::{
    AudioBeat, AudioCutPoint, AudioEnergyPoint, AudioOnset, AudioRhythmDiagnostics, AudioSection,
    AudioTimeRange,
};

use super::{HOP_SIZE, MAXIMUM_CUT_POINTS, MAXIMUM_SILENCE_REGIONS};

pub(super) fn build_energy_curve(
    rms: &[f32],
    peaks: &[f32],
    sample_rate: u32,
    maximum_points: usize,
) -> Vec<AudioEnergyPoint> {
    let count = maximum_points.min(rms.len());
    (0..count)
        .map(|bucket| {
            let start = bucket * rms.len() / count;
            let end = ((bucket + 1) * rms.len() / count).max(start + 1);
            let bucket_rms = rms[start..end].iter().sum::<f32>() / (end - start) as f32;
            let peak = peaks[start..end].iter().copied().fold(0.0_f32, f32::max);
            let center = (start + end) as f64 * 0.5 * HOP_SIZE as f64 / f64::from(sample_rate);
            AudioEnergyPoint {
                time_seconds: center,
                rms: bucket_rms.clamp(0.0, 1.0),
                peak: peak.clamp(0.0, 1.0),
            }
        })
        .collect()
}

pub(super) fn build_sections(
    energy: &[AudioEnergyPoint],
    duration_seconds: f64,
    maximum_sections: usize,
) -> Vec<AudioSection> {
    if energy.is_empty() {
        return Vec::new();
    }
    let radius = 4;
    let mut novelty = vec![0.0_f32; energy.len()];
    for position in radius..energy.len().saturating_sub(radius) {
        let before = energy[position - radius..position]
            .iter()
            .map(|point| point.rms)
            .sum::<f32>()
            / radius as f32;
        let after = energy[position..position + radius]
            .iter()
            .map(|point| point.rms)
            .sum::<f32>()
            / radius as f32;
        novelty[position] = (after - before).abs();
    }
    let mean = novelty.iter().sum::<f32>() / novelty.len() as f32;
    let deviation = (novelty
        .iter()
        .map(|value| (*value - mean).powi(2))
        .sum::<f32>()
        / novelty.len() as f32)
        .sqrt();
    let maximum_novelty = novelty.iter().copied().fold(0.0_f32, f32::max);
    let mut candidates = (1..energy.len().saturating_sub(1))
        .filter(|position| {
            novelty[*position] >= mean + deviation * 0.75
                && novelty[*position] >= novelty[*position - 1]
                && novelty[*position] > novelty[*position + 1]
                && energy[*position].time_seconds >= 6.0
                && duration_seconds - energy[*position].time_seconds >= 6.0
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| {
        novelty[*right]
            .partial_cmp(&novelty[*left])
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.cmp(right))
    });
    let mut boundaries = Vec::new();
    for candidate in candidates {
        let time = energy[candidate].time_seconds;
        if boundaries
            .iter()
            .all(|other: &usize| (energy[*other].time_seconds - time).abs() >= 8.0)
        {
            boundaries.push(candidate);
            if boundaries.len() + 1 >= maximum_sections {
                break;
            }
        }
    }
    boundaries.sort_unstable();
    let overall = energy.iter().map(|point| point.rms).sum::<f32>() / energy.len() as f32;
    let mut starts = vec![0];
    starts.extend(boundaries.iter().copied());
    let mut ends = boundaries;
    ends.push(energy.len());
    starts
        .into_iter()
        .zip(ends)
        .map(|(start, end)| {
            let points = &energy[start..end];
            let mean_energy =
                points.iter().map(|point| point.rms).sum::<f32>() / points.len() as f32;
            let split = (points.len() / 2).max(1);
            let first = points[..split].iter().map(|point| point.rms).sum::<f32>() / split as f32;
            let second_points = &points[split.min(points.len())..];
            let second = if second_points.is_empty() {
                first
            } else {
                second_points.iter().map(|point| point.rms).sum::<f32>()
                    / second_points.len() as f32
            };
            let character = if mean_energy < overall * 0.65 {
                "quiet"
            } else if mean_energy > overall * 1.35 {
                "peak"
            } else if second > first * 1.18 {
                "build"
            } else if first > second * 1.18 {
                "release"
            } else {
                "steady"
            };
            let confidence = if start == 0 || maximum_novelty <= f32::EPSILON {
                0.35
            } else {
                (novelty[start] / maximum_novelty).clamp(0.0, 1.0)
            };
            AudioSection {
                start_seconds: if start == 0 {
                    0.0
                } else {
                    energy[start].time_seconds
                },
                end_seconds: if end == energy.len() {
                    duration_seconds
                } else {
                    energy[end].time_seconds
                },
                character: character.to_owned(),
                mean_energy,
                confidence,
            }
        })
        .collect()
}

pub(super) fn build_rhythm_diagnostics(
    onsets: &[AudioOnset],
    beats: &[AudioBeat],
    sections: &[AudioSection],
    energy: &[AudioEnergyPoint],
    duration_seconds: f64,
) -> AudioRhythmDiagnostics {
    let duration = duration_seconds.max(f64::EPSILON) as f32;
    let strong_onsets = onsets.iter().filter(|onset| onset.strength >= 0.65).count();
    let silence_points = energy.iter().filter(|point| point.rms <= 0.01).count();
    let silence_ratio = if energy.is_empty() {
        0.0
    } else {
        silence_points as f32 / energy.len() as f32
    };
    let mut audible_rms = energy
        .iter()
        .map(|point| point.rms)
        .filter(|value| value.is_finite() && *value > 0.000_1)
        .collect::<Vec<_>>();
    audible_rms.sort_by(f32::total_cmp);
    let dynamic_range_db = if audible_rms.len() < 2 {
        0.0
    } else {
        let low = audible_rms[(audible_rms.len() - 1) / 10];
        let high = audible_rms[(audible_rms.len() - 1) * 9 / 10];
        (20.0 * (high / low.max(0.000_1)).log10()).clamp(0.0, 96.0)
    };

    let silence_regions = build_silence_regions(energy, duration_seconds);
    let mut cut_points = sections
        .iter()
        .skip(1)
        .map(|section| AudioCutPoint {
            time_seconds: section.start_seconds,
            kind: "section_boundary".to_owned(),
            strength: (0.5 + section.confidence * 0.5).clamp(0.0, 1.0),
        })
        .chain(
            onsets
                .iter()
                .filter(|onset| onset.strength >= 0.65)
                .map(|onset| AudioCutPoint {
                    time_seconds: onset.time_seconds,
                    kind: "strong_onset".to_owned(),
                    strength: onset.strength,
                }),
        )
        .chain(
            beats
                .iter()
                .filter(|beat| beat.phrase_position == 1 && beat.strength >= 0.35)
                .map(|beat| AudioCutPoint {
                    time_seconds: beat.time_seconds,
                    kind: "phrase_boundary".to_owned(),
                    strength: (beat.strength * 0.75).clamp(0.0, 1.0),
                }),
        )
        .collect::<Vec<_>>();
    cut_points.sort_by(|left, right| {
        right
            .strength
            .total_cmp(&left.strength)
            .then_with(|| left.time_seconds.total_cmp(&right.time_seconds))
    });
    let mut recommended_cut_points = Vec::with_capacity(MAXIMUM_CUT_POINTS);
    for candidate in cut_points {
        if recommended_cut_points.iter().all(|point: &AudioCutPoint| {
            (point.time_seconds - candidate.time_seconds).abs() >= 0.08
        }) {
            recommended_cut_points.push(candidate);
            if recommended_cut_points.len() == MAXIMUM_CUT_POINTS {
                break;
            }
        }
    }
    recommended_cut_points.sort_by(|left, right| left.time_seconds.total_cmp(&right.time_seconds));

    AudioRhythmDiagnostics {
        onset_rate_per_second: onsets.len() as f32 / duration,
        strong_onset_rate_per_second: strong_onsets as f32 / duration,
        dynamic_range_db,
        silence_ratio,
        silence_regions,
        recommended_cut_points,
    }
}

fn build_silence_regions(
    energy: &[AudioEnergyPoint],
    duration_seconds: f64,
) -> Vec<AudioTimeRange> {
    if energy.is_empty() || duration_seconds <= 0.0 {
        return Vec::new();
    }
    let step = duration_seconds / energy.len() as f64;
    let mut ranges = Vec::new();
    let mut open = None;
    for (index, point) in energy.iter().enumerate() {
        if point.rms <= 0.01 {
            open.get_or_insert(index);
        } else if let Some(start) = open.take() {
            push_silence_region(&mut ranges, start, index, step, duration_seconds);
        }
        if ranges.len() == MAXIMUM_SILENCE_REGIONS {
            return ranges;
        }
    }
    if let Some(start) = open {
        push_silence_region(&mut ranges, start, energy.len(), step, duration_seconds);
    }
    ranges.truncate(MAXIMUM_SILENCE_REGIONS);
    ranges
}

fn push_silence_region(
    ranges: &mut Vec<AudioTimeRange>,
    start_index: usize,
    end_index: usize,
    step: f64,
    duration_seconds: f64,
) {
    let start_seconds = start_index as f64 * step;
    let end_seconds = (end_index as f64 * step).min(duration_seconds);
    if end_seconds - start_seconds >= 0.25 {
        ranges.push(AudioTimeRange {
            start_seconds,
            end_seconds,
        });
    }
}
