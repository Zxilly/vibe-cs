use vibe_cs_domain::{AudioSpectralBand, AudioSpectralMap, AudioSpectralPoint};

use super::{FRAME_SIZE, HOP_SIZE, SPECTRAL_BAND_CAPACITY, SPECTRAL_FLOOR_DB, SPECTRAL_MAP_POINTS};

pub(super) fn spectral_bands(sample_rate: u32) -> Vec<AudioSpectralBand> {
    let nyquist = sample_rate as f32 * 0.5;
    [
        ("sub_bass", 20.0_f32, 60.0_f32),
        ("bass", 60.0, 250.0),
        ("low_mid", 250.0, 500.0),
        ("mid", 500.0, 2_000.0),
        ("presence", 2_000.0, 4_000.0),
        ("brilliance", 4_000.0, 8_000.0),
    ]
    .into_iter()
    .filter_map(|(label, lower_hz, upper_hz)| {
        let upper_hz = upper_hz.min(nyquist);
        (lower_hz < upper_hz).then(|| AudioSpectralBand {
            label: label.to_owned(),
            lower_hz,
            upper_hz,
        })
    })
    .collect()
}

pub(super) fn spectral_frame_features(
    powers: &[f32],
    sample_rate: u32,
    bands: &[AudioSpectralBand],
) -> ([f32; SPECTRAL_BAND_CAPACITY], f32, f32) {
    let bin_hz = sample_rate as f32 / FRAME_SIZE as f32;
    let total = powers.iter().copied().sum::<f32>();
    if total <= f32::EPSILON {
        return ([0.0; SPECTRAL_BAND_CAPACITY], 0.0, 0.0);
    }
    let centroid = powers
        .iter()
        .copied()
        .enumerate()
        .map(|(bin, power)| bin as f32 * bin_hz * power)
        .sum::<f32>()
        / total;
    let rolloff_target = total * 0.85;
    let mut cumulative = 0.0_f32;
    let mut rolloff = 0.0_f32;
    for (bin, power) in powers.iter().copied().enumerate() {
        cumulative += power;
        if cumulative >= rolloff_target {
            rolloff = bin as f32 * bin_hz;
            break;
        }
    }
    let mut band_powers = [0.0_f32; SPECTRAL_BAND_CAPACITY];
    for (bin, power) in powers.iter().copied().enumerate() {
        let frequency = bin as f32 * bin_hz;
        if let Some((index, _)) = bands.iter().enumerate().find(|(index, band)| {
            frequency >= band.lower_hz
                && (frequency < band.upper_hz
                    || (*index + 1 == bands.len() && frequency <= band.upper_hz))
        }) {
            band_powers[index] += power;
        }
    }
    (band_powers, centroid, rolloff)
}

pub(super) fn build_spectral_map(
    bands: Vec<AudioSpectralBand>,
    frame_band_powers: &[[f32; SPECTRAL_BAND_CAPACITY]],
    frame_centroids: &[f32],
    frame_rolloffs: &[f32],
    flux: &[f32],
    sample_rate: u32,
) -> AudioSpectralMap {
    let count = frame_band_powers.len().min(SPECTRAL_MAP_POINTS);
    if count == 0 || bands.is_empty() {
        return AudioSpectralMap {
            floor_db: SPECTRAL_FLOOR_DB,
            bands,
            points: Vec::new(),
        };
    }
    let maximum_power = frame_band_powers
        .iter()
        .flat_map(|powers| powers.iter().copied())
        .fold(0.0_f32, f32::max);
    let points = (0..count)
        .map(|bucket| {
            let start = bucket * frame_band_powers.len() / count;
            let end = ((bucket + 1) * frame_band_powers.len() / count).max(start + 1);
            let frames = (end - start) as f32;
            let band_levels_db = (0..bands.len())
                .map(|band| {
                    let mean = frame_band_powers[start..end]
                        .iter()
                        .map(|powers| powers[band])
                        .sum::<f32>()
                        / frames;
                    if maximum_power <= f32::EPSILON || mean <= f32::EPSILON {
                        SPECTRAL_FLOOR_DB
                    } else {
                        (10.0 * (mean / maximum_power).log10()).clamp(SPECTRAL_FLOOR_DB, 0.0)
                    }
                })
                .collect();
            let mean = |values: &[f32]| values[start..end].iter().sum::<f32>() / frames;
            AudioSpectralPoint {
                time_seconds: (start + end) as f64 * 0.5 * HOP_SIZE as f64 / f64::from(sample_rate),
                band_levels_db,
                spectral_centroid_hz: mean(frame_centroids),
                spectral_rolloff_hz: mean(frame_rolloffs),
                spectral_flux: mean(flux).clamp(0.0, 1.0),
            }
        })
        .collect();
    AudioSpectralMap {
        floor_db: SPECTRAL_FLOOR_DB,
        bands,
        points,
    }
}

pub(super) fn normalize(values: &mut [f32]) {
    let maximum = values
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .fold(0.0_f32, f32::max);
    if maximum > f32::EPSILON {
        for value in values {
            *value = (*value / maximum).clamp(0.0, 1.0);
        }
    }
}
