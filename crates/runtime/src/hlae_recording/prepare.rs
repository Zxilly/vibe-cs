use std::{collections::HashSet, path::PathBuf};

use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError, HlaeCameraStyle};
use vibe_cs_hlae::{
    CaptureLayers, CaptureSettings, HLAE_SESSION_MAX_TAKES, HlaeBundleLaunchInputs,
    HlaeHudVisibility, HlaePlayerPovPresentation, HlaeRadarVisibility, HlaeVoicePolicy,
    LaunchResolution,
};
use vibe_cs_platform_windows::HlaeSequenceEncoderCapabilityReport;

use crate::recording::verify_recording_demo_content;
use crate::{PreparedRecording, RuntimeHlaeCaptureProgram};

use super::CAPTURE_SCHEDULER_OVERSHOOT_TICKS;
use super::backend::HlaeRecordingBackend;
use super::planning::{
    build_camera_plan, build_player_pov_plan, camera_scene, capture_program_demo_path,
    native_target_bitrate, parse_resolution, take_presentation,
};
use super::roots::{ManagedRecordingRoots, managed_job_path};
use super::runner::HlaeSessionJobContract;

#[derive(Debug, Clone)]
pub(super) struct HlaeRecordingClipContext {
    pub(super) camera_inspection: Option<vibe_cs_application::CameraInspection>,
    pub(super) binding: PreparedRecording,
    pub(super) expected_output_mp4: PathBuf,
    pub(super) job_root: PathBuf,
    pub(super) plan: RuntimeHlaeCaptureProgram,
    pub(super) verified_total_ticks: u32,
    pub(super) maximum_end_overshoot: u32,
    pub(super) capture_stop: u64,
}

#[derive(Debug)]
pub(super) struct HlaeRecordingJobContext {
    pub(super) job_id: Uuid,
    pub(super) config: AppConfig,
    pub(super) roots: ManagedRecordingRoots,
    pub(super) launch_inputs: HlaeBundleLaunchInputs,
    pub(super) target_bitrate_bps: u32,
    pub(super) persistent_pov: bool,
    pub(super) clips: Vec<HlaeRecordingClipContext>,
}

impl HlaeRecordingJobContext {
    pub(super) fn session_contract(&self) -> HlaeSessionJobContract {
        let first = &self.clips[0];
        let shares_demo = self.clips.iter().all(|clip| {
            clip.binding.demo.id == first.binding.demo.id
                && capture_program_demo_path(&clip.plan) == capture_program_demo_path(&first.plan)
                && clip.verified_total_ticks == first.verified_total_ticks
        });
        HlaeSessionJobContract {
            job_id: self.job_id,
            shared_demo: shares_demo.then(|| capture_program_demo_path(&first.plan).to_path_buf()),
            verified_total_ticks: shares_demo.then_some(first.verified_total_ticks),
            take_count: self.clips.len(),
            persistent_pov: self.persistent_pov,
        }
    }
}

impl HlaeRecordingBackend {
    pub(crate) fn capture_settings(config: &AppConfig) -> Result<CaptureSettings, DomainError> {
        let (width, height) = parse_resolution(&config.recording.resolution)?;
        if !matches!(config.recording.fps, 30 | 60) {
            return Err(DomainError::InvalidInput(
                "native HLAE capture supports 30 or 60 FPS".to_owned(),
            ));
        }
        Ok(CaptureSettings {
            fps: config.recording.fps,
            width,
            height,
            record_wav: true,
            layers: CaptureLayers::default(),
        })
    }

    pub(super) fn verify_native_encoder_candidates(
        report: &HlaeSequenceEncoderCapabilityReport,
        require_audio: bool,
    ) -> Result<(), DomainError> {
        if !report.media_foundation_started || report.registered_h264_encoder_count == 0 {
            return Err(DomainError::DependencyUnavailable(format!(
                "Windows H.264 movie encoding is unavailable: {}",
                report.detail
            )));
        }
        if require_audio && report.registered_aac_encoder_count == 0 {
            return Err(DomainError::DependencyUnavailable(format!(
                "Windows AAC movie encoding is unavailable: {}",
                report.detail
            )));
        }
        Ok(())
    }

    fn validate_native_feature_contract(
        _config: &AppConfig,
        items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        if items.is_empty() {
            return Err(DomainError::InvalidInput(
                "recording queue must contain at least one item".to_owned(),
            ));
        }
        if u32::try_from(items.len()).map_or(true, |count| count > HLAE_SESSION_MAX_TAKES) {
            return Err(DomainError::InvalidInput(format!(
                "recording queue exceeds the managed HLAE session limit of {HLAE_SESSION_MAX_TAKES} takes"
            )));
        }
        Ok(())
    }

    /// The job-wide fallback presentation, read from the global
    /// `AppConfig.recording` defaults.
    ///
    /// This is what a shot that carries no presentation of its own records
    /// with. [`take_presentation`] decides, per take, whether the fallback or
    /// the shot's own presentation applies.
    ///
    /// It no longer validates anything: `RecordingDefaults.voice` is a
    /// three-valued enum, so the illegal combination this used to reject
    /// cannot be written down. That is the point of the collapse — the guard
    /// moved from every read to the type.
    pub(crate) fn presentation(config: &AppConfig) -> HlaePlayerPovPresentation {
        HlaePlayerPovPresentation {
            radar: if config.recording.show_radar {
                HlaeRadarVisibility::Visible
            } else {
                HlaeRadarVisibility::Hidden
            },
            hud: if config.recording.show_hud {
                HlaeHudVisibility::Visible
            } else {
                HlaeHudVisibility::DeathNoticesOnly
            },
            camera_fov: config.recording.camera_fov,
            viewmodel_fov: config.recording.viewmodel_fov,
            flash_alpha: config.recording.flash_alpha,
            voice: match config.recording.voice {
                vibe_cs_domain::RecordingVoicePolicy::Muted => HlaeVoicePolicy::Muted,
                vibe_cs_domain::RecordingVoicePolicy::TargetOnly => HlaeVoicePolicy::TargetOnly,
                vibe_cs_domain::RecordingVoicePolicy::AllPlayers => HlaeVoicePolicy::AllPlayers,
            },
        }
    }

    pub(super) async fn prepare_job_context(
        &self,
        config: &AppConfig,
        items: &[PreparedRecording],
    ) -> Result<HlaeRecordingJobContext, DomainError> {
        Self::validate_native_feature_contract(config, items)?;
        let capture = Self::capture_settings(config)?;
        Self::verify_native_encoder_candidates(
            &self.encoder_capability_probe.probe(),
            capture.record_wav,
        )?;
        let fallback_presentation = Self::presentation(config);
        let roots = self.ensure_managed_roots().await?;
        let launch_inputs = self.launch_environment.resolve(
            config,
            LaunchResolution {
                width: capture.width,
                height: capture.height,
            },
        )?;
        let target_bitrate_bps = native_target_bitrate(config)?;
        let job_id = items[0].job_id;
        let first_presentation = take_presentation(fallback_presentation, &items[0].request);
        let persistent_pov = items.len() > 1
            && items.iter().all(|item| {
                item.request.camera_style == HlaeCameraStyle::Pov
                    && item.demo.id == items[0].demo.id
                    && item.segment.player_id == items[0].segment.player_id
                    && item.segment.spectator_slot == items[0].segment.spectator_slot
                    && item.segment.verified_total_ticks == items[0].segment.verified_total_ticks
                    && take_presentation(fallback_presentation, &item.request) == first_presentation
            });
        let persistent_root = managed_job_path(&roots, job_id, 0);
        let mut output_names = HashSet::with_capacity(items.len());
        let mut clips = Vec::with_capacity(items.len());
        for (item_index, item) in items.iter().enumerate() {
            if item.job_id != job_id || item.item_index != item_index {
                return Err(DomainError::Conflict(
                    "recording job items do not match one contiguous immutable job binding"
                        .to_owned(),
                ));
            }
            verify_recording_demo_content(&item.demo, &item.segment.demo_path).await?;
            if !item.segment.demo_path.is_file() {
                return Err(DomainError::DependencyUnavailable(format!(
                    "recording Demo is unavailable: {}",
                    item.segment.demo_path.display()
                )));
            }
            if !output_names.insert(item.segment.output_file_name.clone()) {
                return Err(DomainError::Conflict(
                    "recording job contains duplicate managed output names".to_owned(),
                ));
            }
            let expected_output_mp4 = roots.expected_output(&item.segment.output_file_name)?;
            if expected_output_mp4.exists() {
                return Err(DomainError::Conflict(
                    "recording output already exists".to_owned(),
                ));
            }
            let item_job_root = managed_job_path(&roots, item.job_id, item.item_index);
            let job_root = if persistent_pov {
                persistent_root.clone()
            } else {
                item_job_root
            };
            // Every take resolves its own presentation. A job whose first shot
            // is muted and whose second keeps team voice has to record two
            // different soundtracks, so this cannot be hoisted out of the loop.
            let presentation = take_presentation(fallback_presentation, &item.request);
            let mut camera_inspection = None;
            let mut plan = if item.request.camera_style == HlaeCameraStyle::Pov {
                RuntimeHlaeCaptureProgram::PlayerPov(build_player_pov_plan(
                    item,
                    &job_root,
                    capture.clone(),
                    presentation,
                )?)
            } else {
                let preview = crate::camera_preview::plan_with_local_geometry(
                    camera_scene(item, &capture),
                    self.source_assets.as_deref(),
                )
                .await?;
                tracing::info!(adjusted = preview.adjusted, requested_style = ?preview.requested_style,
                        effective_style = ?preview.effective_style, geometry_unavailable = ?preview.geometry_unavailable,
                        "camera plan inspected before recording");
                camera_inspection = Some(preview.inspection());
                RuntimeHlaeCaptureProgram::Camera(build_camera_plan(
                    item,
                    &job_root,
                    capture.clone(),
                    presentation,
                    preview.shot,
                )?)
            };
            let verified_total_ticks = item.segment.verified_total_ticks.ok_or_else(|| {
                DomainError::DependencyUnavailable(
                    "this Demo must be reanalyzed before recording".to_owned(),
                )
            })?;
            let capture_end_limit = item
                .segment
                .recordable_end_tick
                .unwrap_or(u64::from(verified_total_ticks))
                .min(u64::from(verified_total_ticks));
            // CS2 can report the exact stop tick while the encoded take ends
            // several frames early. Keep the edit and original camera keys fixed.
            let capture_stop = item
                .segment
                .end_tick
                .saturating_add(u64::from(CAPTURE_SCHEDULER_OVERSHOOT_TICKS))
                .min(capture_end_limit);
            if capture_stop > item.segment.end_tick {
                match &mut plan {
                    RuntimeHlaeCaptureProgram::PlayerPov(pov) => pov.end_tick = capture_stop,
                    RuntimeHlaeCaptureProgram::Camera(camera) => {
                        let shot = camera.shots.last_mut().expect("validated camera shot");
                        let mut hold = shot.keyframes.last().expect("validated end key").clone();
                        hold.tick = capture_stop;
                        shot.keyframes.push(hold);
                        shot.end_tick = capture_stop;
                    }
                }
            }
            let maximum_end_overshoot = u32::try_from(
                capture_end_limit
                    .saturating_sub(capture_stop)
                    .min(u64::from(CAPTURE_SCHEDULER_OVERSHOOT_TICKS)),
            )
            .expect("scheduler tolerance is bounded to eight ticks");
            clips.push(HlaeRecordingClipContext {
                camera_inspection,
                binding: item.clone(),
                expected_output_mp4,
                job_root,
                plan,
                verified_total_ticks,
                maximum_end_overshoot,
                capture_stop,
            });
        }
        Ok(HlaeRecordingJobContext {
            job_id,
            config: config.clone(),
            roots,
            launch_inputs,
            target_bitrate_bps,
            persistent_pov,
            clips,
        })
    }
}
