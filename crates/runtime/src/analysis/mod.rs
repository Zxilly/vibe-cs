use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::Semaphore;
use uuid::Uuid;
use vibe_cs_application::{
    AnalysisCancellation, AnalysisPort, AnalysisProgressReporter, ReplayCacheCleanup,
    ReplayCacheStatus, ReplayPayload,
};
use vibe_cs_demo::worker_protocol::WorkerRequest;
use vibe_cs_demo::{
    DemoEngine, ParseCancellation, ValidationLimits, extract_replay, extract_round_replay,
    heatmap_from_rounds, validate_demo,
};
use vibe_cs_domain::{
    AnalysisInputFingerprint, DemoRecord, DomainError, HeatPoint, MatchAnalysis, ReplayArtifact,
    ReplayRequest, RoundReplayArtifact, RoundReplayRequest,
};

use crate::replay_cache::ReplayCache;
use crate::round_replay_cache::RoundReplayCache;

mod errors;
mod execution;
#[cfg(test)]
mod tests;
mod worker;

pub(crate) use self::errors::map_demo_error;
pub use self::worker::DemoWorkerSidecar;

use self::errors::storage_error;
use self::execution::{ANALYSIS_TIMEOUT, run_cancellable_demo_task};

// The editor and recording preflight share the most recent immutable producer run.
type CameraReplayCache = Arc<tokio::sync::Mutex<Option<(Uuid, Arc<ReplayPayload>)>>>;

#[derive(Debug, Clone)]
pub struct RuntimeAnalysisPort {
    storage: vibe_cs_storage::Storage,
    engine: DemoEngine,
    worker: Option<DemoWorkerSidecar>,
    task_dir: PathBuf,
    replay_cache: Arc<ReplayCache>,
    camera_replay: CameraReplayCache,
    round_replay_cache: RoundReplayCache,
    timeout: Duration,
    analysis_gate: Arc<Semaphore>,
}

impl RuntimeAnalysisPort {
    #[must_use]
    pub fn new(
        storage: vibe_cs_storage::Storage,
        task_dir: PathBuf,
        replay_cache_dir: PathBuf,
    ) -> Self {
        Self::new_with_worker(storage, task_dir, replay_cache_dir, None)
    }

    #[must_use]
    pub fn new_with_worker(
        storage: vibe_cs_storage::Storage,
        task_dir: PathBuf,
        replay_cache_dir: PathBuf,
        worker: Option<DemoWorkerSidecar>,
    ) -> Self {
        let round_replay_cache = RoundReplayCache::new(replay_cache_dir.join("rounds"));
        Self {
            storage,
            engine: DemoEngine::default(),
            worker,
            task_dir,
            camera_replay: Arc::default(),
            replay_cache: Arc::new(ReplayCache::new(replay_cache_dir)),
            round_replay_cache,
            timeout: ANALYSIS_TIMEOUT,
            analysis_gate: Arc::new(Semaphore::new(1)),
        }
    }

    async fn generate_replay(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        cancellation: AnalysisCancellation,
    ) -> Result<ReplayArtifact, DomainError> {
        let request = ReplayRequest::from_analysis(
            AnalysisInputFingerprint {
                sha256: demo.content_sha256.clone().ok_or_else(|| {
                    DomainError::DependencyUnavailable(
                        "replay requires a verified source fingerprint; analyze this Demo again"
                            .to_owned(),
                    )
                })?,
                size: demo.file_size,
            },
            analysis,
        )?;
        let demo_path = demo.path.clone();
        if let Some(worker) = &self.worker {
            return worker
                .exchange(
                    self.timeout,
                    WorkerRequest::Replay {
                        demo_path,
                        request: Box::new(request),
                    },
                    "replay",
                    None,
                    cancellation,
                )
                .await;
        }
        run_cancellable_demo_task(cancellation, "replay", move |token| {
            extract_replay(demo_path, &request, &token)
        })
        .await
    }

    async fn prepare_preview(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        cancellation: AnalysisCancellation,
    ) -> Result<(), DomainError> {
        // The cache hashes the entire analysis. Use exactly the team identities
        // and JSON number representation that complete_analysis_run persists.
        let mut projected = analysis.clone();
        projected.normalize_team_continuity();
        let stored: MatchAnalysis = serde_json::to_vec(&projected)
            .and_then(|json| serde_json::from_slice(&json))
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        self.replay_binary_for_analysis(demo, &stored, cancellation)
            .await?;
        Ok(())
    }

    /// Load the compact replay and round cuts from the same immutable analysis.
    /// Keeping them together avoids decoding a second full match in the `WebView`.
    ///
    /// # Errors
    /// Returns an error if the selected run or its replay is unavailable.
    pub async fn viewport_replay(
        &self,
        run_id: Uuid,
    ) -> Result<(Bytes, Vec<(u64, u64)>), DomainError> {
        let source = self
            .storage
            .get_analysis_replay_source(run_id)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| DomainError::NotFound("analysis run".to_owned()))?;
        let bytes = self
            .replay_binary_for_analysis(
                &source.demo,
                &source.analysis,
                AnalysisCancellation::default(),
            )
            .await?;
        let rounds = source
            .analysis
            .rounds
            .iter()
            .map(|r| (r.start_tick, r.end_tick))
            .collect();
        Ok((bytes, rounds))
    }

    async fn replay_binary_for_analysis(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        cancellation: AnalysisCancellation,
    ) -> Result<Bytes, DomainError> {
        self.replay_cache
            .resolve_binary(demo, analysis, || {
                self.generate_replay(demo, analysis, cancellation)
            })
            .await
    }

    async fn replay_for_analysis(
        &self,
        demo: DemoRecord,
        analysis: MatchAnalysis,
    ) -> Result<ReplayPayload, DomainError> {
        self.replay_cache
            .resolve(&demo, &analysis, || {
                self.generate_replay(&demo, &analysis, AnalysisCancellation::default())
            })
            .await
    }

    #[cfg(test)]
    fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn stored_analysis(&self, demo_id: Uuid) -> Result<MatchAnalysis, DomainError> {
        self.storage
            .get_analysis(demo_id)
            .await
            .map_err(|error| DomainError::Internal(error.to_string()))?
            .ok_or_else(|| DomainError::NotFound("demo analysis".to_owned()))
    }

    async fn replay_with_worker<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        worker: &DemoWorkerSidecar,
        request: WorkerRequest,
        label: &str,
    ) -> Result<T, DomainError> {
        worker
            .exchange(
                self.timeout,
                request,
                label,
                None,
                AnalysisCancellation::default(),
            )
            .await
    }
}

#[async_trait]
impl AnalysisPort for RuntimeAnalysisPort {
    async fn validate_input(
        &self,
        demo: DemoRecord,
        cancellation: AnalysisCancellation,
    ) -> Result<AnalysisInputFingerprint, DomainError> {
        let path = PathBuf::from(demo.path);
        let validated =
            run_cancellable_demo_task(cancellation, "Demo validation", move |parse_cancellation| {
                validate_demo(path, ValidationLimits::default(), &parse_cancellation)
            })
            .await?;
        Ok(AnalysisInputFingerprint {
            sha256: validated.sha256,
            size: validated.size,
        })
    }

    async fn analyze(
        &self,
        demo: DemoRecord,
        progress: Arc<dyn AnalysisProgressReporter>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        let _permit = self.acquire_analysis_permit(&cancellation).await?;
        let analysis = self
            .analyze_inner(&demo, progress, cancellation.clone())
            .await?;
        // Keep extraction under the same resource permit. Statistics remain usable
        // when a malformed demo or unavailable cache prevents dense playback.
        if !cancellation.is_cancelled()
            && let Err(error) = self
                .prepare_preview(&demo, &analysis, cancellation.clone())
                .await
        {
            tracing::warn!(%error, demo_id = %demo.id, "could not prepare 3D replay during analysis");
        }
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict(
                "analysis_cancelled_by_user".to_owned(),
            ));
        }
        Ok(analysis)
    }

    async fn replay(&self, demo: DemoRecord) -> Result<ReplayPayload, DomainError> {
        let analysis = self.stored_analysis(demo.id).await?;
        self.replay_for_analysis(demo, analysis).await
    }

    async fn replay_binary(&self, demo: DemoRecord) -> Result<Bytes, DomainError> {
        let analysis = self.stored_analysis(demo.id).await?;
        self.replay_binary_for_analysis(&demo, &analysis, AnalysisCancellation::default())
            .await
    }

    async fn replay_from_run(&self, run_id: Uuid) -> Result<Arc<ReplayPayload>, DomainError> {
        let mut cache = self.camera_replay.lock().await;
        if let Some((id, replay)) = cache.as_ref()
            && *id == run_id
        {
            return Ok(Arc::clone(replay));
        }
        let source = self
            .storage
            .get_analysis_replay_source(run_id)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| DomainError::NotFound("analysis run".to_owned()))?;
        let replay = Arc::new(
            self.replay_for_analysis(source.demo, source.analysis)
                .await?,
        );
        *cache = Some((run_id, Arc::clone(&replay)));
        Ok(replay)
    }

    async fn replay_frames_from_run(
        &self,
        run_id: Uuid,
        start_tick: u64,
        end_tick: u64,
    ) -> Result<Vec<vibe_cs_domain::ReplayFrame>, DomainError> {
        let source = self
            .storage
            .get_analysis_replay_source(run_id)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| DomainError::NotFound("analysis run".to_owned()))?;
        let frames = self
            .replay_cache
            .resolve_frames(&source.demo, &source.analysis, start_tick, end_tick, || {
                self.generate_replay(
                    &source.demo,
                    &source.analysis,
                    AnalysisCancellation::default(),
                )
            })
            .await?;
        Ok(crate::recording::capture_replay_frames(
            &frames, start_tick, end_tick,
        ))
    }

    async fn cached_replay_frames_from_run(
        &self,
        run_id: Uuid,
        start_tick: u64,
        end_tick: u64,
    ) -> Result<Option<Vec<vibe_cs_domain::ReplayFrame>>, DomainError> {
        let Some(source) = self
            .storage
            .get_analysis_replay_source(run_id)
            .await
            .map_err(storage_error)?
        else {
            return Ok(None);
        };
        let Some(frames) = self
            .replay_cache
            .try_read_cached_frames(&source.demo, &source.analysis, start_tick, end_tick)
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(crate::recording::capture_replay_frames(
            &frames, start_tick, end_tick,
        )))
    }

    async fn replay_round(
        &self,
        run_id: Uuid,
        round: u32,
    ) -> Result<RoundReplayArtifact, DomainError> {
        let source = self
            .storage
            .get_analysis_replay_source(run_id)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| DomainError::NotFound("analysis run".to_owned()))?;
        let request = RoundReplayRequest::from_analysis(
            run_id,
            &source.fingerprint,
            &source.analysis,
            round,
        )?;
        self.round_replay_cache
            .resolve(&request, || async {
                if let Some(worker) = &self.worker {
                    return self
                        .replay_with_worker(
                            worker,
                            WorkerRequest::ReplayRound {
                                demo_path: source.demo.path.clone(),
                                request: Box::new(request.clone()),
                            },
                            "round replay",
                        )
                        .await;
                }
                tracing::warn!(
                    "demo worker was not found; using the in-process selected-round parser with panic isolation"
                );
                let demo_path = PathBuf::from(source.demo.path);
                let request = request.clone();
                tokio::task::spawn_blocking(move || {
                    extract_round_replay(
                        demo_path,
                        &request,
                        &ParseCancellation::default(),
                    )
                    .map_err(map_demo_error)
                })
                .await
                .map_err(|error| {
                    DomainError::Internal(format!("selected-round replay task failed: {error}"))
                })?
            })
            .await
    }

    async fn heatmap(&self, demo: DemoRecord) -> Result<Vec<HeatPoint>, DomainError> {
        let analysis = self.stored_analysis(demo.id).await?;
        heatmap_from_rounds(&analysis.rounds).map_err(map_demo_error)
    }

    async fn replay_cache_status(&self) -> Result<ReplayCacheStatus, DomainError> {
        self.replay_cache.status().await
    }

    async fn clear_replay_cache(&self) -> Result<ReplayCacheCleanup, DomainError> {
        self.camera_replay.lock().await.take();
        self.replay_cache.clear().await
    }
}
