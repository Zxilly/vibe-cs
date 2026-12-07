use std::path::PathBuf;

use vibe_cs_domain::MediaAsset;

use crate::{ApiError, ApiResult, AppState};

use super::MulticamSyncMethod;

const AUDIO_SYNC_SAMPLES_PER_SECOND: usize = 100;
const MAXIMUM_AUDIO_SYNC_SECONDS: usize = 30;

#[derive(Debug, Clone)]
pub(super) struct AngleAlignment {
    pub(super) asset: MediaAsset,
    pub(super) timeline_start: f64,
    pub(super) source_in: f64,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "finite positive media duration is converted only to a 100..=10,000 waveform bucket count"
)]
pub(super) async fn align_assets(
    state: &AppState,
    assets: Vec<MediaAsset>,
    method: MulticamSyncMethod,
    marker_label: Option<&str>,
) -> ApiResult<Vec<AngleAlignment>> {
    let raw_offsets = match method {
        MulticamSyncMethod::Timecode => {
            let mut starts = Vec::with_capacity(assets.len());
            for asset in &assets {
                let probe = state.media.probe(PathBuf::from(&asset.path)).await?;
                starts.push(probe.timecode_start_seconds.ok_or_else(|| {
                    ApiError::invalid(format!(
                        "asset {} has no embedded source timecode",
                        asset.name
                    ))
                })?);
            }
            let reference = starts[0];
            starts.into_iter().map(|start| start - reference).collect()
        }
        MulticamSyncMethod::Marker => {
            let label = marker_label
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .ok_or_else(|| ApiError::invalid("marker sync requires one exact marker label"))?;
            let points = assets
                .iter()
                .map(|asset| {
                    asset
                        .markers
                        .iter()
                        .find(|marker| marker.label == label)
                        .map(|marker| marker.time)
                        .ok_or_else(|| {
                            ApiError::invalid(format!(
                                "asset {} has no marker named {label}",
                                asset.name
                            ))
                        })
                })
                .collect::<ApiResult<Vec<_>>>()?;
            let reference = points[0];
            points.into_iter().map(|point| reference - point).collect()
        }
        MulticamSyncMethod::Audio => {
            let mut waveforms = Vec::with_capacity(assets.len());
            for asset in &assets {
                if !asset.has_audio {
                    return Err(ApiError::invalid(format!(
                        "asset {} has no audio for synchronization",
                        asset.name
                    )));
                }
                let buckets = ((asset.duration_seconds.unwrap_or(0.0)
                    * AUDIO_SYNC_SAMPLES_PER_SECOND as f64)
                    .ceil() as usize)
                    .clamp(AUDIO_SYNC_SAMPLES_PER_SECOND, 10_000);
                waveforms.push(
                    state
                        .media
                        .waveform(PathBuf::from(&asset.path), buckets)
                        .await?,
                );
            }
            let reference = &waveforms[0];
            let mut offsets = vec![0.0];
            for waveform in waveforms.iter().skip(1) {
                offsets.push(audio_alignment_offset(
                    reference,
                    waveform,
                    AUDIO_SYNC_SAMPLES_PER_SECOND,
                )?);
            }
            offsets
        }
    };
    Ok(assets
        .into_iter()
        .zip(raw_offsets)
        .map(|(asset, offset)| AngleAlignment {
            asset,
            timeline_start: offset.max(0.0),
            source_in: (-offset).max(0.0),
        })
        .collect())
}

pub(super) fn audio_alignment_offset(
    reference: &[f32],
    candidate: &[f32],
    sample_rate: usize,
) -> ApiResult<f64> {
    let maximum_lag = MAXIMUM_AUDIO_SYNC_SECONDS
        .checked_mul(sample_rate)
        .and_then(|value| isize::try_from(value).ok())
        .ok_or_else(|| ApiError::invalid("audio synchronization window is too large"))?;
    let candidate_len = isize::try_from(candidate.len())
        .map_err(|_| ApiError::invalid("audio synchronization input is too large"))?;
    let mut best: Option<(isize, f64)> = None;
    for lag in -maximum_lag..=maximum_lag {
        let mut count = 0_usize;
        let mut sum_reference = 0.0_f64;
        let mut sum_candidate = 0.0_f64;
        let mut sum_reference_sq = 0.0_f64;
        let mut sum_candidate_sq = 0.0_f64;
        let mut dot = 0.0_f64;
        for (index, left) in reference.iter().copied().enumerate() {
            let candidate_index = isize::try_from(index)
                .map_err(|_| ApiError::invalid("audio synchronization input is too large"))?
                - lag;
            if candidate_index < 0 || candidate_index >= candidate_len {
                continue;
            }
            let candidate_index = usize::try_from(candidate_index)
                .map_err(|_| ApiError::invalid("audio synchronization offset is invalid"))?;
            let right = candidate[candidate_index];
            let left = f64::from(left);
            let right = f64::from(right);
            count += 1;
            sum_reference += left;
            sum_candidate += right;
            sum_reference_sq += left * left;
            sum_candidate_sq += right * right;
            dot += left * right;
        }
        if count < sample_rate {
            continue;
        }
        let count = f64::from(
            u32::try_from(count)
                .map_err(|_| ApiError::invalid("audio synchronization input is too large"))?,
        );
        let covariance = dot - sum_reference * sum_candidate / count;
        let left_energy = sum_reference_sq - sum_reference * sum_reference / count;
        let right_energy = sum_candidate_sq - sum_candidate * sum_candidate / count;
        let score = covariance
            / (left_energy.max(0.0) * right_energy.max(0.0))
                .sqrt()
                .max(1e-9);
        if score.is_finite() && best.is_none_or(|(_, current)| score > current) {
            best = Some((lag, score));
        }
    }
    let (lag, score) =
        best.ok_or_else(|| ApiError::invalid("audio synchronization has no overlapping signal"))?;
    if score < 0.2 {
        return Err(ApiError::invalid(
            "audio synchronization confidence is too low",
        ));
    }
    let lag = f64::from(
        i32::try_from(lag)
            .map_err(|_| ApiError::invalid("audio synchronization offset is too large"))?,
    );
    let sample_rate = f64::from(
        u32::try_from(sample_rate)
            .map_err(|_| ApiError::invalid("audio synchronization sample rate is too large"))?,
    );
    Ok(lag / sample_rate)
}
