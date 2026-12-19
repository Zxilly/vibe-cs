use std::{io::Read as _, sync::Arc};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError, HlaeCameraStyle, RecordedClip, RecordingJob};
use vibe_cs_platform_windows::ProcessCancellation;

use crate::recording::verify_recording_demo_content;
use crate::{
    HlaeTakeStabilityPolicy, PreparedRecording, RecordingBackend, RecordingCancellation,
    RecordingProgressSink, RuntimeHlaeSessionError, RuntimeHlaeSessionRequest,
};

use super::backend::HlaeRecordingBackend;
use super::errors::session_error;
use super::{
    CAPTURE_SCHEDULER_OVERSHOOT_TICKS, MANAGED_CAPTURE_BACKEND, SESSION_RUNNER_SHUTDOWN_MARGIN,
};

#[async_trait]
impl RecordingBackend for HlaeRecordingBackend {
    async fn recover_orphaned_job(&self, job: &RecordingJob) -> Result<(), DomainError> {
        let roots = self.ensure_managed_roots().await?;
        let job_id = job.id;
        tokio::task::spawn_blocking(move || roots.cleanup_job_staging(job_id))
            .await
            .map_err(|error| {
                DomainError::CleanupFailed(format!(
                    "managed HLAE staging cleanup task failed: {error}"
                ))
            })?
    }

    async fn commit_recorded_clip(
        &self,
        job_id: Uuid,
        item_index: usize,
        _clip: &RecordedClip,
    ) -> Result<(), DomainError> {
        self.session_runner
            .acknowledge_published_take(job_id, item_index)
            .await
            .map_err(session_error)
    }

    async fn preflight(
        &self,
        config: &AppConfig,
        items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        let _context = self.prepare_job_context(config, items).await?;
        Ok(())
    }

    async fn begin_job(
        &self,
        config: &AppConfig,
        items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        let context = Arc::new(self.prepare_job_context(config, items).await?);
        let job_id = context.job_id;
        let contract = context.session_contract();
        {
            let mut contexts = self.job_contexts.lock().map_err(|_| {
                DomainError::Internal("HLAE job context lock was poisoned".to_owned())
            })?;
            match contexts.entry(job_id) {
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(context);
                }
                std::collections::hash_map::Entry::Occupied(_) => {
                    return Err(DomainError::Conflict(
                        "recording job already has an active HLAE preflight context".to_owned(),
                    ));
                }
            }
        }
        if let Err(error) = self.session_runner.begin_job(contract).await {
            self.job_contexts
                .lock()
                .map_err(|_| {
                    DomainError::Internal("HLAE job context lock was poisoned".to_owned())
                })?
                .remove(&job_id);
            let primary = session_error(error);
            return match self.session_runner.finish_job(job_id).await {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(DomainError::CleanupFailed(format!(
                    "{primary}; persistent HLAE session cleanup also failed: {}",
                    session_error(cleanup)
                ))),
            };
        }
        Ok(())
    }

    async fn finish_job(&self, job_id: Uuid) -> Result<(), DomainError> {
        let context = self
            .job_contexts
            .lock()
            .map_err(|_| DomainError::Internal("HLAE job context lock was poisoned".to_owned()))?
            .remove(&job_id);
        if let Some(context) = context {
            self.session_runner
                .finish_job(job_id)
                .await
                .map_err(session_error)?;
            let _ = context.roots.cleanup_job_staging(job_id);
        }
        Ok(())
    }

    async fn record(
        &self,
        config: &AppConfig,
        item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict("recording was cancelled".to_owned()));
        }
        let context = self.job_context(item.job_id)?;
        if context.config != *config {
            return Err(DomainError::Conflict(
                "recording configuration changed after immutable HLAE preflight".to_owned(),
            ));
        }
        let clip_context = context.clips.get(item.item_index).ok_or_else(|| {
            DomainError::Conflict(
                "recording item is not bound to the active HLAE job context".to_owned(),
            )
        })?;
        if clip_context.binding != *item {
            return Err(DomainError::Conflict(
                "recording item changed after immutable HLAE preflight".to_owned(),
            ));
        }
        verify_recording_demo_content(&item.demo, &item.segment.demo_path).await?;
        let roots = &context.roots;
        let expected_output_mp4 = &clip_context.expected_output_mp4;
        if expected_output_mp4.exists() {
            return Err(DomainError::Conflict(
                "recording output already exists".to_owned(),
            ));
        }
        let process_cancellation = ProcessCancellation::default();
        let session_timeouts = self.session_timeouts;
        let request = RuntimeHlaeSessionRequest {
            job_id: item.job_id,
            take_index: item.item_index,
            capture_program: clip_context.plan.clone(),
            launch_inputs: context.launch_inputs.clone(),
            verified_total_ticks: clip_context.verified_total_ticks,
            managed_job_root: clip_context.job_root.clone(),
            output_mp4: expected_output_mp4.clone(),
            target_bitrate_bps: context.target_bitrate_bps,
            max_start_overshoot_ticks: CAPTURE_SCHEDULER_OVERSHOOT_TICKS,
            max_end_overshoot_ticks: clip_context.maximum_end_overshoot,
            take_stability: HlaeTakeStabilityPolicy::default(),
            timeouts: session_timeouts,
            cancellation: process_cancellation.clone(),
        };
        let running = self.session_runner.run(request, progress.clone());
        tokio::pin!(running);
        let result = tokio::select! {
            result = &mut running => result,
            () = cancellation.cancelled() => {
                process_cancellation.cancel();
                match tokio::time::timeout(
                    session_timeouts
                        .cancellation_grace
                        .saturating_add(SESSION_RUNNER_SHUTDOWN_MARGIN),
                    &mut running,
                ).await {
                    Ok(result) => result,
                    Err(_) => Err(RuntimeHlaeSessionError::CancellationTimedOut {
                        phase: "stopping the managed HLAE session runner",
                        timeout: session_timeouts
                            .cancellation_grace
                            .saturating_add(SESSION_RUNNER_SHUTDOWN_MARGIN),
                    }),
                }
            }
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                let abort = self
                    .session_runner
                    .abort_job(item.job_id)
                    .await
                    .map_err(session_error);
                let primary = Self::error_after_output_cleanup(
                    roots,
                    expected_output_mp4,
                    session_error(error),
                )
                .await;
                let _ = roots.cleanup_job_staging(item.job_id);
                return match abort {
                    Ok(()) => Err(primary),
                    Err(abort) => Err(DomainError::CleanupFailed(format!(
                        "{primary}; persistent HLAE session abort also failed: {abort}"
                    ))),
                };
            }
        };
        let validated_output = match roots
            .validate_published_output(expected_output_mp4, &result.output_path)
        {
            Ok(path) => path,
            Err(error) => {
                return Err(
                    Self::error_after_output_cleanup(roots, expected_output_mp4, error).await,
                );
            }
        };
        if let Err(error) = verify_recording_demo_content(&item.demo, &item.segment.demo_path).await
        {
            return Err(Self::error_after_output_cleanup(roots, expected_output_mp4, error).await);
        }
        if cancellation.is_cancelled() {
            return Err(Self::error_after_output_cleanup(
                roots,
                expected_output_mp4,
                DomainError::Conflict("recording was cancelled".to_owned()),
            )
            .await);
        }
        let duration_seconds =
            std::time::Duration::from_nanos(result.duration_100ns.saturating_mul(100))
                .as_secs_f64();
        if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
            return Err(Self::error_after_output_cleanup(
                roots,
                expected_output_mp4,
                DomainError::Internal(
                    "native HLAE encoder returned an invalid duration".to_owned(),
                ),
            )
            .await);
        }
        let output_sha256 = match hash_output_file(&validated_output, result.output_bytes) {
            Ok(hash) => hash,
            Err(error) => {
                return Err(
                    Self::error_after_output_cleanup(roots, expected_output_mp4, error).await,
                );
            }
        };
        let spec_fingerprint = item.request.spec_fingerprint(&config.recording)?;
        Ok(RecordedClip {
            id: Uuid::new_v4(),
            path: validated_output.to_string_lossy().into_owned(),
            title: item.segment.title.clone(),
            duration_seconds,
            demo_id: Some(item.demo.id),
            player_name: item.segment.player_name.clone(),
            category: item.segment.category.clone(),
            tags: item.segment.tags.clone(),
            metadata: json!({
                "request_id": item.request.id,
                "spec_fingerprint": spec_fingerprint,
                "capture_backend": MANAGED_CAPTURE_BACKEND,
                "managed_recordings_root": roots.recordings.to_string_lossy(),
                "managed_output_identity": validated_output.to_string_lossy(),
                "output_sha256": output_sha256,
                "artifact_manifest": result.manifest_path,
                "loader_process_id": result.loader_process_id,
                "game_process_id": result.game_process_id,
                "scheduled_start_tick": item.segment.start_tick,
                "scheduled_end_tick": clip_context.capture_stop,
                "edit_end_tick": item.segment.end_tick,
                "observed_start_tick": result.observed_start_tick,
                "observed_end_tick": result.observed_end_tick,
                "observer_steam_id64": result.observer_steam_id64.map(|value| value.to_string()),
                "observer_mode_raw": result.observer_mode_raw,
                "observer_identity_validation": if item.request.camera_style == HlaeCameraStyle::Pov { "continuous_bridge_lock_with_start_and_stop_evidence" } else { "not_required_for_camera_path" },
                "camera_style": clip_context.camera_inspection.as_ref().map_or(item.request.camera_style, |inspection| inspection.effective_style),
                "camera_inspection": clip_context.camera_inspection,
                "observer_verified_before_capture_tick": result.observer_verified_before_capture_tick,
                "observer_verified_at_capture_stop_tick": result.observer_verified_at_capture_stop_tick,
                "output_bytes": result.output_bytes,
                "frame_count": result.frame_count,
                "audio_stream_included": result.audio_stream_included,
                "video_codec": "H.264",
                "audio_codec": if result.audio_stream_included { "AAC" } else { "none" },
            }),
            created_at: Utc::now(),
        })
    }
}

fn hash_output_file(path: &std::path::Path, expected_bytes: u64) -> Result<String, DomainError> {
    if expected_bytes == 0 {
        return Err(DomainError::Internal(
            "native HLAE encoder produced an empty MP4 output".to_owned(),
        ));
    }
    let mut file = std::fs::File::open(path).map_err(|error| {
        DomainError::Internal(format!(
            "unable to open published recording output {}: {error}",
            path.display()
        ))
    })?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut total = 0_u64;
    loop {
        let count = file.read(&mut buffer).map_err(|error| {
            DomainError::Internal(format!(
                "unable to hash published recording output {}: {error}",
                path.display()
            ))
        })?;
        if count == 0 {
            break;
        }
        total = total.saturating_add(count as u64);
        hash.update(&buffer[..count]);
    }
    if total != expected_bytes {
        return Err(DomainError::Conflict(
            "published recording output byte size changed during verification".to_owned(),
        ));
    }
    Ok(hex::encode(hash.finalize()))
}
