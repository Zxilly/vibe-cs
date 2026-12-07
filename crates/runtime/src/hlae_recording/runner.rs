use std::{collections::HashMap, fmt, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_hlae::{
    HlaeBundleLaunchInputs, HlaeDiscoverySource, LaunchResolution, discover_managed_hlae,
};
use vibe_cs_integrations::{discover_active_cs2_user_config, discover_paths};
use vibe_cs_platform_windows::{
    HlaeSequenceEncoderCapabilityReport, probe_hlae_sequence_encoder_capabilities,
};

use crate::hlae_session::RuntimeHlaePersistentSession;
use crate::{
    RecordingProgressSink, RuntimeHlaeSessionError, RuntimeHlaeSessionEvidence,
    RuntimeHlaeSessionOrchestrator, RuntimeHlaeSessionRequest,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HlaeRecordingSessionResult {
    pub(super) output_path: PathBuf,
    pub(super) output_bytes: u64,
    pub(super) frame_count: u64,
    pub(super) duration_100ns: u64,
    pub(super) manifest_path: PathBuf,
    pub(super) loader_process_id: u32,
    pub(super) game_process_id: u32,
    pub(super) observed_start_tick: u32,
    pub(super) observed_end_tick: u32,
    pub(super) observer_steam_id64: Option<u64>,
    pub(super) observer_mode_raw: Option<u8>,
    pub(super) observer_verified_before_capture_tick: Option<u32>,
    pub(super) observer_verified_at_capture_stop_tick: Option<u32>,
    pub(super) audio_stream_included: bool,
}

/// Immutable job-level sharing facts used by persistent session runners.
/// `shared_demo` is present only when every session take is bound to the same
/// verified Demo and total-tick authority; other jobs remain safely
/// representable as isolated takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HlaeSessionJobContract {
    pub(super) job_id: Uuid,
    pub(super) shared_demo: Option<PathBuf>,
    pub(super) verified_total_ticks: Option<u32>,
    pub(super) take_count: usize,
    pub(super) persistent_pov: bool,
}

#[async_trait]
pub(super) trait HlaeSessionRunner: fmt::Debug + Send + Sync {
    async fn begin_job(
        &self,
        _contract: HlaeSessionJobContract,
    ) -> Result<(), RuntimeHlaeSessionError> {
        Ok(())
    }

    async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
        progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError>;

    async fn acknowledge_published_take(
        &self,
        _job_id: Uuid,
        _take_index: usize,
    ) -> Result<(), RuntimeHlaeSessionError> {
        Ok(())
    }

    async fn abort_job(&self, _job_id: Uuid) -> Result<(), RuntimeHlaeSessionError> {
        Ok(())
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), RuntimeHlaeSessionError> {
        Ok(())
    }
}

#[async_trait]
impl HlaeSessionRunner for RuntimeHlaeSessionOrchestrator {
    async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
        progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        let evidence =
            RuntimeHlaeSessionOrchestrator::run_with_progress(self, request, progress).await?;
        Ok(recording_session_result(evidence))
    }
}

fn recording_session_result(evidence: RuntimeHlaeSessionEvidence) -> HlaeRecordingSessionResult {
    HlaeRecordingSessionResult {
        output_path: evidence.mp4_summary.output_path,
        output_bytes: evidence.mp4_summary.output_bytes,
        frame_count: evidence.mp4_summary.frame_count,
        duration_100ns: evidence.mp4_summary.video_duration_100ns,
        manifest_path: evidence.artifact_manifest,
        loader_process_id: evidence.loader_process_id,
        game_process_id: evidence.game_process_id,
        observed_start_tick: evidence.observed_capture_span.start_tick(),
        observed_end_tick: evidence.observed_capture_span.end_tick(),
        observer_steam_id64: evidence
            .observer_evidence
            .map(vibe_cs_hlae::ObservedPlayerPov::steam_id64),
        observer_mode_raw: evidence
            .observer_evidence
            .map(vibe_cs_hlae::ObservedPlayerPov::observer_mode),
        observer_verified_before_capture_tick: evidence
            .observer_evidence
            .map(vibe_cs_hlae::ObservedPlayerPov::verified_before_capture_tick),
        observer_verified_at_capture_stop_tick: evidence
            .observer_evidence
            .and_then(vibe_cs_hlae::ObservedPlayerPov::verified_at_capture_stop_tick),
        audio_stream_included: evidence.mp4_summary.audio_stream_included,
    }
}

#[derive(Debug, Default)]
pub(super) struct PersistentRuntimeHlaeSessionRunner {
    orchestrator: RuntimeHlaeSessionOrchestrator,
    jobs: tokio::sync::Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<PersistentRuntimeHlaeJob>>>>,
}

#[derive(Debug)]
struct PersistentRuntimeHlaeJob {
    contract: HlaeSessionJobContract,
    session: Option<RuntimeHlaePersistentSession>,
    acknowledged_takes: usize,
}

#[async_trait]
impl HlaeSessionRunner for PersistentRuntimeHlaeSessionRunner {
    async fn begin_job(
        &self,
        contract: HlaeSessionJobContract,
    ) -> Result<(), RuntimeHlaeSessionError> {
        if !contract.persistent_pov {
            return Ok(());
        }
        let job_id = contract.job_id;
        let mut jobs = self.jobs.lock().await;
        if jobs.contains_key(&job_id) {
            return Err(vibe_cs_hlae::HlaeError::InvalidPlan(
                "persistent HLAE job is already registered".to_owned(),
            )
            .into());
        }
        jobs.insert(
            job_id,
            Arc::new(tokio::sync::Mutex::new(PersistentRuntimeHlaeJob {
                contract,
                session: None,
                acknowledged_takes: 0,
            })),
        );
        Ok(())
    }

    async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
        progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        let job = self.jobs.lock().await.get(&request.job_id).cloned();
        let Some(job) = job else {
            return self
                .orchestrator
                .run_with_progress(request, progress)
                .await
                .map(recording_session_result);
        };
        let mut job = job.lock().await;
        if request.take_index == 0 {
            if job.session.is_some() || job.acknowledged_takes != 0 {
                return Err(vibe_cs_hlae::HlaeError::InvalidPlan(
                    "persistent HLAE first Take was already started".to_owned(),
                )
                .into());
            }
            let (session, evidence) = self
                .orchestrator
                .begin_persistent_with_progress(request, progress)
                .await?;
            job.session = Some(session);
            return Ok(recording_session_result(evidence));
        }
        if request.take_index != job.acknowledged_takes {
            return Err(vibe_cs_hlae::HlaeError::InvalidPlan(
                "persistent HLAE next Take requires the previous database ACK".to_owned(),
            )
            .into());
        }
        let session = job.session.as_mut().ok_or_else(|| {
            RuntimeHlaeSessionError::from(vibe_cs_hlae::HlaeError::InvalidPlan(
                "persistent HLAE session was not opened".to_owned(),
            ))
        })?;
        self.orchestrator
            .capture_next_persistent_with_progress(session, request, progress)
            .await
            .map(recording_session_result)
    }

    async fn acknowledge_published_take(
        &self,
        job_id: Uuid,
        take_index: usize,
    ) -> Result<(), RuntimeHlaeSessionError> {
        let job = self.jobs.lock().await.get(&job_id).cloned();
        let Some(job) = job else {
            return Ok(());
        };
        let mut job = job.lock().await;
        if take_index != job.acknowledged_takes || take_index >= job.contract.take_count {
            return Err(vibe_cs_hlae::HlaeError::InvalidPlan(
                "persistent HLAE database ACK is out of sequence".to_owned(),
            )
            .into());
        }
        job.acknowledged_takes += 1;
        Ok(())
    }

    async fn finish_job(&self, job_id: Uuid) -> Result<(), RuntimeHlaeSessionError> {
        let job = self.jobs.lock().await.remove(&job_id);
        let Some(job) = job else {
            return Ok(());
        };
        let mut job = job.lock().await;
        let Some(session) = job.session.take() else {
            return Ok(());
        };
        self.orchestrator.finish_persistent(session).await
    }

    async fn abort_job(&self, job_id: Uuid) -> Result<(), RuntimeHlaeSessionError> {
        let job = self.jobs.lock().await.remove(&job_id);
        let Some(job) = job else {
            return Ok(());
        };
        let mut job = job.lock().await;
        let Some(session) = job.session.take() else {
            return Ok(());
        };
        self.orchestrator.abort_persistent(session)
    }
}

pub(super) trait HlaeLaunchEnvironment: fmt::Debug + Send + Sync {
    fn resolve(
        &self,
        config: &AppConfig,
        resolution: LaunchResolution,
    ) -> Result<HlaeBundleLaunchInputs, DomainError>;
}

pub(super) trait HlaeEncoderCapabilityProbe: fmt::Debug + Send + Sync {
    fn probe(&self) -> HlaeSequenceEncoderCapabilityReport;
}

#[derive(Debug)]
pub(super) struct SystemHlaeEncoderCapabilityProbe;

impl HlaeEncoderCapabilityProbe for SystemHlaeEncoderCapabilityProbe {
    fn probe(&self) -> HlaeSequenceEncoderCapabilityReport {
        probe_hlae_sequence_encoder_capabilities()
    }
}

#[cfg(test)]
#[derive(Debug)]
pub(super) struct AvailableHlaeEncoderCapabilityProbe;

#[cfg(test)]
impl HlaeEncoderCapabilityProbe for AvailableHlaeEncoderCapabilityProbe {
    fn probe(&self) -> HlaeSequenceEncoderCapabilityReport {
        HlaeSequenceEncoderCapabilityReport {
            status: vibe_cs_platform_windows::HlaeSequenceEncoderProbeStatus::EncoderCandidatesRegistered,
            media_foundation_started: true,
            registered_h264_encoder_count: 1,
            registered_hardware_h264_encoder_count: 0,
            registered_aac_encoder_count: 1,
            end_to_end_mp4_encode_verified: false,
            detail: "deterministic test capability inventory".to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct SystemHlaeLaunchEnvironment {
    pub(super) hlae_root: PathBuf,
}

impl HlaeLaunchEnvironment for SystemHlaeLaunchEnvironment {
    fn resolve(
        &self,
        config: &AppConfig,
        resolution: LaunchResolution,
    ) -> Result<HlaeBundleLaunchInputs, DomainError> {
        if !cfg!(windows) {
            return Err(DomainError::DependencyUnavailable(
                "managed HLAE movie capture is supported only on Windows".to_owned(),
            ));
        }
        let discovery = discover_managed_hlae(&self.hlae_root);
        let installation = discovery.installation.ok_or_else(|| {
            DomainError::DependencyUnavailable(
                "the bundled HLAE movie engine is missing or failed integrity verification"
                    .to_owned(),
            )
        })?;
        if installation.source != HlaeDiscoverySource::Managed {
            return Err(DomainError::DependencyUnavailable(
                "recording requires the integrity-verified app-managed movie engine".to_owned(),
            ));
        }
        let paths = discover_paths(config);
        let game_executable = paths.cs2.ok_or_else(|| {
            DomainError::DependencyUnavailable("CS2 executable was not found".to_owned())
        })?;
        let steam_executable = paths.steam.ok_or_else(|| {
            DomainError::DependencyUnavailable("Steam executable was not found".to_owned())
        })?;
        let user_config_directory =
            discover_active_cs2_user_config(&steam_executable).map_err(|error| {
                DomainError::DependencyUnavailable(format!(
                    "active Steam CS2 configuration is unavailable: {error}"
                ))
            })?;
        Ok(HlaeBundleLaunchInputs {
            installation,
            game_executable,
            steam_executable,
            user_config_directory: Some(user_config_directory),
            resolution,
        })
    }
}
