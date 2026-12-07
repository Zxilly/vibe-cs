use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;
use vibe_cs_application::{
    AnalysisCancellation, AnalysisPort, AnalysisProgressReporter, ReplayCacheCleanup,
    ReplayCacheStatus, ReplayPayload,
};
use vibe_cs_demo::worker_protocol::WorkerRequest;
use vibe_cs_demo::{
    DemoEngine, DemoError, ParseCancellation, ValidationLimits,
    create_terminal_tail_repair_copy_cancellable, extract_replay, extract_round_replay,
    heatmap_from_rounds, validate_demo,
};
use vibe_cs_domain::{
    AnalysisInputFingerprint, DemoRecord, DomainError, HeatPoint, MatchAnalysis, ReplayArtifact,
    ReplayRequest, RoundReplayArtifact, RoundReplayRequest,
};

use crate::replay_cache::ReplayCache;
use crate::round_replay_cache::RoundReplayCache;

mod worker;

pub use worker::DemoWorkerSidecar;

const ANALYSIS_TIMEOUT: Duration = Duration::from_mins(12);
const REPAIR_CLEANUP_ATTEMPTS: usize = 6;
const REPAIR_CLEANUP_RETRY_DELAY: Duration = Duration::from_millis(25);

#[derive(Debug)]
struct RepairCopyCleanup {
    path: PathBuf,
    armed: bool,
}

impl Drop for RepairCopyCleanup {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeAnalysisPort {
    storage: vibe_cs_storage::Storage,
    engine: DemoEngine,
    worker: Option<DemoWorkerSidecar>,
    task_dir: PathBuf,
    replay_cache: ReplayCache,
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
            replay_cache: ReplayCache::new(replay_cache_dir),
            round_replay_cache,
            timeout: ANALYSIS_TIMEOUT,
            analysis_gate: Arc::new(Semaphore::new(1)),
        }
    }

    async fn replay_binary_for_analysis(
        &self,
        demo: DemoRecord,
        analysis: MatchAnalysis,
    ) -> Result<Vec<u8>, DomainError> {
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
            &analysis,
        )?;
        self.replay_cache
            .resolve_binary(&demo, &analysis, || async {
                if let Some(worker) = &self.worker {
                    return self
                        .replay_with_worker::<ReplayArtifact>(
                            worker,
                            WorkerRequest::Replay {
                                demo_path: demo.path.clone(),
                                request: Box::new(request),
                            },
                            "replay",
                        )
                        .await;
                }
                let path = demo.path.clone();
                tokio::task::spawn_blocking(move || {
                    extract_replay(path, &request, &ParseCancellation::default())
                        .map_err(map_demo_error)
                })
                .await
                .map_err(|error| DomainError::Internal(format!("replay task failed: {error}")))?
            })
            .await
    }

    async fn replay_for_analysis(
        &self,
        demo: DemoRecord,
        analysis: MatchAnalysis,
    ) -> Result<ReplayPayload, DomainError> {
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
            &analysis,
        )?;
        self.replay_cache
            .resolve(&demo, &analysis, || async {
                if let Some(worker) = &self.worker {
                    return self
                        .replay_with_worker::<ReplayArtifact>(
                            worker,
                            WorkerRequest::Replay {
                                demo_path: demo.path.clone(),
                                request: Box::new(request),
                            },
                            "replay",
                        )
                        .await;
                }
                let path = demo.path.clone();
                tokio::task::spawn_blocking(move || {
                    extract_replay(path, &request, &ParseCancellation::default())
                        .map_err(map_demo_error)
                })
                .await
                .map_err(|error| {
                    DomainError::Internal(format!("replay extraction task failed: {error}"))
                })?
            })
            .await
    }

    #[cfg(test)]
    fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn analyze_inner(
        &self,
        demo: &DemoRecord,
        progress: Arc<dyn AnalysisProgressReporter>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        let initial = self
            .analyze_direct(demo, Some(progress), cancellation.clone())
            .await;
        if initial.is_ok() {
            return initial;
        }
        if initial
            .as_ref()
            .is_err_and(|error| !should_attempt_terminal_tail_recovery(error))
        {
            return initial;
        }
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict(
                "analysis_cancelled_by_user".to_owned(),
            ));
        }
        tokio::fs::create_dir_all(&self.task_dir)
            .await
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict(
                "analysis_cancelled_by_user".to_owned(),
            ));
        }
        let repair_path = self
            .task_dir
            .join(format!(".repair-{}.dem", Uuid::new_v4()));
        let source_path = PathBuf::from(&demo.path);
        let destination = repair_path.clone();
        let repair = run_cancellable_repair_task(
            cancellation.clone(),
            repair_path,
            move |parse_cancellation| {
                create_terminal_tail_repair_copy_cancellable(
                    source_path,
                    destination,
                    &parse_cancellation,
                )
            },
        )
        .await;
        if cancellation.is_cancelled() {
            if let Ok(Some(copy)) = &repair
                && let Err(error) = remove_repair_copy(&copy.path).await
            {
                return Err(DomainError::CleanupFailed(format!(
                    "terminal-tail repair copy {} could not be removed after cancellation: {error}",
                    copy.path.display()
                )));
            }
            return Err(DomainError::Conflict(
                "analysis_cancelled_by_user".to_owned(),
            ));
        }
        let copy = match repair {
            Ok(Some(copy)) => copy,
            Ok(None) => return initial,
            Err(error) => return Err(error),
        };
        tracing::warn!(
            source_bytes = copy.source_bytes,
            copied_bytes = copy.copied_bytes,
            "analyzing a bounded repair copy after terminal-tail recovery"
        );
        let mut cleanup = RepairCopyCleanup {
            path: copy.path.clone(),
            armed: true,
        };
        let mut repaired_demo = demo.clone();
        repaired_demo.path = copy.path.to_string_lossy().into_owned();
        let result = self
            .analyze_direct(&repaired_demo, None, cancellation)
            .await;
        match remove_repair_copy(&cleanup.path).await {
            Ok(()) => {
                cleanup.armed = false;
                result
            }
            Err(error) => Err(DomainError::CleanupFailed(format!(
                "{}; terminal-tail repair copy {} could not be removed after repaired analysis: {error}",
                result.as_ref().err().map_or(
                    "repaired analysis completed".to_owned(),
                    ToString::to_string
                ),
                cleanup.path.display()
            ))),
        }
    }

    async fn acquire_analysis_permit(
        &self,
        cancellation: &AnalysisCancellation,
    ) -> Result<OwnedSemaphorePermit, DomainError> {
        tokio::select! {
            permit = Arc::clone(&self.analysis_gate).acquire_owned() => permit.map_err(|_| {
                DomainError::Internal("demo analysis resource gate closed".to_owned())
            }),
            () = cancellation.cancelled() => Err(DomainError::Conflict(
                "analysis_cancelled_by_user".to_owned(),
            )),
        }
    }

    async fn analyze_direct(
        &self,
        demo: &DemoRecord,
        progress: Option<Arc<dyn AnalysisProgressReporter>>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        if let Some(worker) = &self.worker {
            return self
                .analyze_with_worker(worker, demo, progress, cancellation)
                .await;
        }
        tracing::warn!(
            "demo worker was not found; using the in-process parser with panic isolation"
        );
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict(
                "analysis_cancelled_by_user".to_owned(),
            ));
        }
        if let Some(progress) = progress {
            progress.parser_started().await?;
        }
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict(
                "analysis_cancelled_by_user".to_owned(),
            ));
        }
        let parse_cancellation = ParseCancellation::default();
        let parsing = self
            .engine
            .analyze(&demo.path, demo.id, parse_cancellation.clone());
        await_in_process_analysis(cancellation, parse_cancellation, self.timeout, parsing).await
    }

    async fn analyze_with_worker(
        &self,
        worker: &DemoWorkerSidecar,
        demo: &DemoRecord,
        progress: Option<Arc<dyn AnalysisProgressReporter>>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        worker
            .exchange(
                self.timeout,
                WorkerRequest::Analyze {
                    demo_path: demo.path.clone(),
                    demo_id: demo.id,
                },
                "analysis",
                progress,
                cancellation,
            )
            .await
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

async fn remove_repair_copy(path: &Path) -> std::io::Result<()> {
    for attempt in 0..REPAIR_CLEANUP_ATTEMPTS {
        match tokio::fs::remove_file(path).await {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) if attempt + 1 == REPAIR_CLEANUP_ATTEMPTS => return Err(error),
            Err(_) => tokio::time::sleep(REPAIR_CLEANUP_RETRY_DELAY).await,
        }
    }
    unreachable!("repair cleanup attempts are non-zero")
}

async fn run_cancellable_demo_task<T, F>(
    cancellation: AnalysisCancellation,
    context: &'static str,
    operation: F,
) -> Result<T, DomainError>
where
    T: Send + 'static,
    F: FnOnce(ParseCancellation) -> Result<T, DemoError> + Send + 'static,
{
    let parse_cancellation = ParseCancellation::default();
    let operation_cancellation = parse_cancellation.clone();
    let mut task = tokio::task::spawn_blocking(move || operation(operation_cancellation));
    tokio::select! {
        result = &mut task => result
            .map_err(|error| DomainError::Internal(format!("{context} task failed: {error}")))?
            .map_err(map_demo_error),
        () = cancellation.cancelled() => {
            parse_cancellation.cancel();
            let _ = task.await.map_err(|error| {
                DomainError::Internal(format!("{context} task failed while stopping: {error}"))
            })?;
            Err(DomainError::Conflict("analysis_cancelled_by_user".to_owned()))
        }
    }
}

async fn run_cancellable_repair_task<T, F>(
    cancellation: AnalysisCancellation,
    repair_path: PathBuf,
    operation: F,
) -> Result<T, DomainError>
where
    T: Send + 'static,
    F: FnOnce(ParseCancellation) -> Result<T, DemoError> + Send + 'static,
{
    let parse_cancellation = ParseCancellation::default();
    let operation_cancellation = parse_cancellation.clone();
    let mut task = tokio::task::spawn_blocking(move || operation(operation_cancellation));
    let result = tokio::select! {
        biased;
        () = cancellation.cancelled() => {
            parse_cancellation.cancel();
            match task.await {
                Ok(_) => Err(DomainError::Conflict("analysis_cancelled_by_user".to_owned())),
                Err(error) => Err(DomainError::CleanupFailed(format!(
                    "terminal-tail repair inspection stopped without a cleanup acknowledgement: {error}"
                ))),
            }
        }
        result = &mut task => match result {
            Ok(result) => result.map_err(map_demo_error),
            Err(error) => Err(DomainError::CleanupFailed(format!(
                "terminal-tail repair inspection stopped without a cleanup acknowledgement: {error}"
            ))),
        },
    };
    if result.is_err()
        && let Err(error) = remove_repair_copy(&repair_path).await
    {
        let primary = result
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        return Err(DomainError::CleanupFailed(format!(
            "{primary}; terminal-tail repair copy {} could not be removed after {REPAIR_CLEANUP_ATTEMPTS} attempts: {error}",
            repair_path.display()
        )));
    }
    result
}

async fn await_in_process_analysis<F>(
    cancellation: AnalysisCancellation,
    parse_cancellation: ParseCancellation,
    timeout: Duration,
    parsing: F,
) -> Result<MatchAnalysis, DomainError>
where
    F: Future<Output = Result<MatchAnalysis, DemoError>>,
{
    tokio::pin!(parsing);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    tokio::select! {
        result = &mut parsing => result.map_err(map_demo_error),
        () = cancellation.cancelled() => {
            parse_cancellation.cancel();
            let _ = parsing.await;
            Err(DomainError::Conflict("analysis_cancelled_by_user".to_owned()))
        }
        () = &mut deadline => {
            parse_cancellation.cancel();
            let _ = parsing.await;
            Err(DomainError::Conflict(format!(
                "demo analysis exceeded {} seconds and was cancelled",
                timeout.as_secs()
            )))
        }
    }
}

fn should_attempt_terminal_tail_recovery(error: &DomainError) -> bool {
    matches!(
        error,
        DomainError::InvalidInput(message) if message.starts_with("demo parser failed:")
    )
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
        self.analyze_inner(&demo, progress, cancellation).await
    }

    async fn replay(&self, demo: DemoRecord) -> Result<ReplayPayload, DomainError> {
        let analysis = self.stored_analysis(demo.id).await?;
        self.replay_for_analysis(demo, analysis).await
    }

    async fn replay_binary(&self, demo: DemoRecord) -> Result<Vec<u8>, DomainError> {
        let analysis = self.stored_analysis(demo.id).await?;
        self.replay_binary_for_analysis(demo, analysis).await
    }

    async fn replay_from_run(&self, run_id: Uuid) -> Result<ReplayPayload, DomainError> {
        let source = self
            .storage
            .get_analysis_replay_source(run_id)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| DomainError::NotFound("analysis run".to_owned()))?;
        self.replay_for_analysis(source.demo, source.analysis).await
    }

    async fn replay_binary_from_run(&self, run_id: Uuid) -> Result<Vec<u8>, DomainError> {
        let source = self
            .storage
            .get_analysis_replay_source(run_id)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| DomainError::NotFound("analysis run".to_owned()))?;
        self.replay_binary_for_analysis(source.demo, source.analysis)
            .await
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
                        .replay_with_worker(worker, WorkerRequest::ReplayRound { demo_path: source.demo.path.clone(), request: Box::new(request.clone()) }, "round replay")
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
        self.replay_cache.clear().await
    }
}

fn storage_error(error: vibe_cs_storage::StorageError) -> DomainError {
    match error {
        vibe_cs_storage::StorageError::Domain(error) => error,
        error => DomainError::Internal(error.to_string()),
    }
}

pub(crate) fn map_demo_error(error: DemoError) -> DomainError {
    match error {
        error @ DemoError::NotFound(_) => DomainError::NotFound(error.to_string()),
        error @ (DemoError::NotAFile(_)
        | DemoError::UnsupportedExtension(_)
        | DemoError::TooSmall { .. }
        | DemoError::TooLarge { .. }
        | DemoError::InvalidMagic
        | DemoError::EventLimitExceeded { .. }
        | DemoError::ParserResourceLimit { .. }
        | DemoError::UnsafeArchivePath(_)
        | DemoError::ArchiveEntryLimit(_)
        | DemoError::ArchiveSizeLimit(_)
        | DemoError::ArchiveDemoLimit(_)
        | DemoError::DuplicateArchivePath(_)
        | DemoError::UnsafeArchiveFileType(_)
        | DemoError::ArchiveCompressionRatio(_)
        | DemoError::EmptyDemoArchive
        | DemoError::MetadataUnavailable(_)
        | DemoError::Parse(_)) => DomainError::InvalidInput(error.to_string()),
        DemoError::Cancelled => DomainError::Conflict("demo analysis was cancelled".to_owned()),
        DemoError::Unavailable { capability, reason } => {
            DomainError::DependencyUnavailable(format!("{capability}: {reason}"))
        }
        error @ (DemoError::ParserPanicked
        | DemoError::Join(_)
        | DemoError::Io { .. }
        | DemoError::Zip(_)
        | DemoError::Walk(_)) => DomainError::Internal(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        sync::atomic::{AtomicUsize, Ordering},
        time::Instant,
    };

    use chrono::Utc;
    use serde_json::json;
    use sha2::{Digest as _, Sha256};
    use tempfile::TempDir;
    use vibe_cs_application::{
        AnalysisCancellation, AnalysisProgressReporter, ReplayCacheState, ReplayFidelityMode,
    };
    use vibe_cs_domain::{DemoStatus, EventKind, PlayerStats, RoundSummary, TimelineEvent};

    use super::*;

    #[derive(Debug)]
    struct IgnoredAnalysisProgress;

    #[async_trait]
    impl AnalysisProgressReporter for IgnoredAnalysisProgress {
        async fn parser_started(&self) -> Result<(), DomainError> {
            Ok(())
        }
    }

    #[cfg(windows)]
    #[derive(Debug)]
    struct StalledAnalysisProgress;

    #[cfg(windows)]
    #[async_trait]
    impl AnalysisProgressReporter for StalledAnalysisProgress {
        async fn parser_started(&self) -> Result<(), DomainError> {
            std::future::pending().await
        }
    }

    #[derive(Debug, Default)]
    struct CountingAnalysisProgress(AtomicUsize);

    #[async_trait]
    impl AnalysisProgressReporter for CountingAnalysisProgress {
        async fn parser_started(&self) -> Result<(), DomainError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct NotifyingAnalysisProgress {
        entered: tokio::sync::Notify,
    }

    #[async_trait]
    impl AnalysisProgressReporter for NotifyingAnalysisProgress {
        async fn parser_started(&self) -> Result<(), DomainError> {
            self.entered.notify_one();
            Ok(())
        }
    }

    async fn persist_completed_analysis(
        storage: &vibe_cs_storage::Storage,
        analysis: MatchAnalysis,
    ) {
        let demo = storage.get_demo(analysis.demo_id).await.unwrap().unwrap();
        let fingerprint = AnalysisInputFingerprint {
            sha256: demo.content_sha256.unwrap(),
            size: demo.file_size,
        };
        storage
            .set_demo_status(demo.id, DemoStatus::Discovered)
            .await
            .unwrap();
        let run_id = storage.start_analysis_run(demo.id).await.unwrap().run.id;
        storage
            .bind_analysis_run_input(run_id, fingerprint.clone())
            .await
            .unwrap();
        storage.mark_analysis_parser_started(run_id).await.unwrap();
        storage
            .mark_analysis_input_revalidation_started(run_id)
            .await
            .unwrap();
        storage
            .mark_analysis_projection_started(run_id)
            .await
            .unwrap();
        storage
            .complete_analysis_run(run_id, analysis, fingerprint)
            .await
            .unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn timed_out_worker_is_terminated_without_waiting_for_a_response() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let worker_path = directory.path().join("slow-worker.cmd");
        std::fs::write(
            &worker_path,
            "@echo off\r\n\"%SystemRoot%\\System32\\ping.exe\" -n 30 127.0.0.1 > nul\r\n",
        )
        .expect("slow worker fixture");
        let worker = DemoWorkerSidecar::for_script(&worker_path);
        let task_dir = directory.path().join("worker-tasks");
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        let port = RuntimeAnalysisPort::new_with_worker(
            storage,
            task_dir.clone(),
            directory.path().join("cache"),
            Some(worker.clone()),
        )
        .with_timeout(Duration::from_millis(25));
        let demo = DemoRecord {
            id: Uuid::new_v4(),
            path: "C:/unused/current.dem".to_owned(),
            file_name: "current.dem".to_owned(),
            display_name: "Current".to_owned(),
            source: "test".to_owned(),
            status: DemoStatus::Analyzing,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: Vec::new(),
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 512,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        for progress in [
            Arc::new(IgnoredAnalysisProgress) as Arc<dyn AnalysisProgressReporter>,
            Arc::new(StalledAnalysisProgress),
        ] {
            let error = tokio::time::timeout(
                Duration::from_secs(5),
                port.analyze_with_worker(
                    &worker,
                    &demo,
                    Some(progress),
                    AnalysisCancellation::default(),
                ),
            )
            .await
            .expect("deadline includes the progress reporter")
            .expect_err("slow worker must time out");
            assert!(error.to_string().contains("terminated"));
        }
        assert!(!task_dir.exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cancelled_worker_is_killed_and_reaped_during_transfer() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let worker_path = directory.path().join("cancel-worker.cmd");
        let completed_marker = directory.path().join("worker-completed.marker");
        std::fs::write(
            &worker_path,
            format!(
                "@echo off\r\n\"%SystemRoot%\\System32\\ping.exe\" -n 30 127.0.0.1 > nul\r\necho completed > \"{}\"\r\n",
                completed_marker.display()
            ),
        )
        .expect("slow worker fixture");
        let worker = DemoWorkerSidecar::for_script(&worker_path);
        let task_dir = directory.path().join("worker-tasks");
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        let port = RuntimeAnalysisPort::new_with_worker(
            storage,
            task_dir.clone(),
            directory.path().join("cache"),
            Some(worker.clone()),
        )
        .with_timeout(Duration::from_secs(30));
        let demo = DemoRecord {
            id: Uuid::new_v4(),
            path: "C:/unused/current.dem".to_owned(),
            file_name: "current.dem".to_owned(),
            display_name: "Current".to_owned(),
            source: "test".to_owned(),
            status: DemoStatus::Analyzing,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: Vec::new(),
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 512,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let progress = Arc::new(NotifyingAnalysisProgress::default());
        let (source, cancellation) = AnalysisCancellation::channel();
        let task_port = port.clone();
        let task_progress = Arc::clone(&progress);
        let task = tokio::spawn(async move {
            task_port
                .analyze_with_worker(&worker, &demo, Some(task_progress), cancellation)
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), progress.entered.notified())
            .await
            .expect("worker started");

        source.cancel();
        let error = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("worker cancellation")
            .expect("worker task")
            .expect_err("worker must be cancelled");

        assert!(error.to_string().contains("cancelled"));
        assert!(!task_dir.exists());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !completed_marker.exists(),
            "cancelled worker was still alive"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn worker_spawn_failure_creates_no_task_directory() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let worker_path = directory.path().join("invalid-worker.exe");
        std::fs::write(&worker_path, b"not a Windows executable").expect("worker fixture");
        let worker = DemoWorkerSidecar::new(
            worker_path.clone(),
            hex::encode(Sha256::digest(std::fs::read(&worker_path).unwrap())),
        )
        .expect("worker descriptor");
        let task_dir = directory.path().join("worker-tasks");
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        let port = RuntimeAnalysisPort::new_with_worker(
            storage,
            task_dir.clone(),
            directory.path().join("cache"),
            Some(worker.clone()),
        );
        let demo = DemoRecord {
            id: Uuid::new_v4(),
            path: "C:/unused/current.dem".to_owned(),
            file_name: "current.dem".to_owned(),
            display_name: "Current".to_owned(),
            source: "test".to_owned(),
            status: DemoStatus::Analyzing,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: Vec::new(),
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 512,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        port.analyze_with_worker(&worker, &demo, None, AnalysisCancellation::default())
            .await
            .expect_err("invalid executable must not spawn");

        assert!(!task_dir.exists());
    }

    #[test]
    fn demo_errors_map_to_stable_domain_categories() {
        assert!(matches!(
            map_demo_error(DemoError::NotFound(PathBuf::from("missing.dem"))),
            DomainError::NotFound(_)
        ));
        assert!(matches!(
            map_demo_error(DemoError::InvalidMagic),
            DomainError::InvalidInput(_)
        ));
        assert!(matches!(
            map_demo_error(DemoError::ParserResourceLimit {
                resource: "game events".to_owned(),
                limit: 500_000,
                actual: 500_001,
            }),
            DomainError::InvalidInput(message)
                if message.starts_with("demo parser resource limit exceeded")
        ));
        assert!(matches!(
            map_demo_error(DemoError::Unavailable {
                capability: "replay",
                reason: "coordinates are absent".to_owned(),
            }),
            DomainError::DependencyUnavailable(_)
        ));
        assert!(matches!(
            map_demo_error(DemoError::ParserPanicked),
            DomainError::Internal(_)
        ));
    }

    #[test]
    fn production_analysis_budget_covers_large_real_demos() {
        assert!(ANALYSIS_TIMEOUT >= Duration::from_mins(10));
    }

    #[test]
    fn terminal_tail_recovery_is_only_considered_for_parser_failures() {
        assert!(should_attempt_terminal_tail_recovery(
            &DomainError::InvalidInput("demo parser failed: unexpected EOF".to_owned())
        ));
        assert!(!should_attempt_terminal_tail_recovery(
            &DomainError::Conflict(
                "demo worker exceeded 720 seconds and was terminated".to_owned()
            )
        ));
        assert!(!should_attempt_terminal_tail_recovery(
            &DomainError::InvalidInput("invalid Source 2 demo magic".to_owned())
        ));
        assert!(!should_attempt_terminal_tail_recovery(
            &DomainError::Internal(
                "demo parser panicked while handling malformed input".to_owned()
            )
        ));
    }

    #[tokio::test]
    async fn timeout_cancels_in_process_analysis() {
        let storage = vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage");
        let port = RuntimeAnalysisPort::new(
            storage,
            PathBuf::from("unused"),
            PathBuf::from("unused-cache"),
        )
        .with_timeout(Duration::ZERO);
        assert_eq!(port.timeout, Duration::ZERO);
    }

    #[tokio::test]
    async fn analysis_resource_gate_allows_only_one_heavy_worker() {
        let storage = vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage");
        let port = RuntimeAnalysisPort::new(
            storage,
            PathBuf::from("unused"),
            PathBuf::from("unused-cache"),
        );
        let first = port
            .acquire_analysis_permit(&AnalysisCancellation::default())
            .await
            .expect("first permit");
        let second_port = port.clone();
        let mut second = tokio::spawn(async move {
            second_port
                .acquire_analysis_permit(&AnalysisCancellation::default())
                .await
                .expect("second permit")
        });

        assert!(
            tokio::time::timeout(Duration::from_millis(25), &mut second)
                .await
                .is_err(),
            "a second high-memory parser must wait for the first one"
        );
        drop(first);
        let _second_permit = tokio::time::timeout(Duration::from_secs(1), second)
            .await
            .expect("second permit should become available")
            .expect("permit task");
    }

    #[tokio::test]
    async fn cancelling_while_queued_does_not_start_a_heavy_worker() {
        let storage = vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage");
        let port = RuntimeAnalysisPort::new(
            storage,
            PathBuf::from("unused"),
            PathBuf::from("unused-cache"),
        );
        let _blocker = port
            .acquire_analysis_permit(&AnalysisCancellation::default())
            .await
            .expect("occupy gate");
        let (cancellation_source, cancellation) = AnalysisCancellation::channel();
        let progress = Arc::new(CountingAnalysisProgress::default());
        let task_port = port.clone();
        let task_progress = Arc::clone(&progress);
        let task = tokio::spawn(async move {
            task_port
                .analyze(
                    DemoRecord {
                        id: Uuid::new_v4(),
                        path: "C:/unused/queued.dem".to_owned(),
                        file_name: "queued.dem".to_owned(),
                        display_name: "Queued".to_owned(),
                        source: "test".to_owned(),
                        status: DemoStatus::Analyzing,
                        map_name: None,
                        match_date: None,
                        duration_seconds: None,
                        total_rounds: None,
                        team_a_name: None,
                        team_b_name: None,
                        team_a_score: None,
                        team_b_score: None,
                        player_names: Vec::new(),
                        remark: String::new(),
                        content_sha256: Some("a".repeat(64)),
                        file_size: 512,
                        created_at: Utc::now(),
                        updated_at: Utc::now(),
                    },
                    task_progress,
                    cancellation,
                )
                .await
        });
        tokio::task::yield_now().await;

        cancellation_source.cancel();
        let error = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("queued cancellation")
            .expect("analysis task")
            .expect_err("queued analysis must be cancelled");

        assert!(error.to_string().contains("cancelled"));
        assert_eq!(progress.0.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn cancelling_a_blocking_demo_task_waits_until_the_operation_stops() {
        let (source, cancellation) = AnalysisCancellation::channel();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped_by_task = Arc::clone(&stopped);
        let task = tokio::spawn(async move {
            run_cancellable_demo_task(cancellation, "fixture", move |parse_cancellation| {
                let _ = entered_tx.send(());
                while !parse_cancellation.is_cancelled() {
                    std::thread::yield_now();
                }
                stopped_by_task.store(true, Ordering::SeqCst);
                Err::<(), _>(DemoError::Cancelled)
            })
            .await
        });
        entered_rx.await.expect("blocking task entered");

        source.cancel();
        let error = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("blocking task stopped")
            .expect("join blocking bridge")
            .expect_err("cancelled blocking task");

        assert!(error.to_string().contains("cancelled"));
        assert!(stopped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn cancelling_in_process_analysis_waits_for_the_parser_future_to_stop() {
        let (source, cancellation) = AnalysisCancellation::channel();
        let parse_cancellation = ParseCancellation::default();
        let observed_cancellation = parse_cancellation.clone();
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped_by_parser = Arc::clone(&stopped);
        let parsing = async move {
            while !observed_cancellation.is_cancelled() {
                tokio::task::yield_now().await;
            }
            stopped_by_parser.store(true, Ordering::SeqCst);
            Err::<MatchAnalysis, _>(DemoError::Cancelled)
        };
        let task = tokio::spawn(await_in_process_analysis(
            cancellation,
            parse_cancellation,
            Duration::from_secs(30),
            parsing,
        ));
        tokio::task::yield_now().await;

        source.cancel();
        let error = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("in-process parser stopped")
            .expect("parser bridge")
            .expect_err("parser cancelled");

        assert!(error.to_string().contains("cancelled"));
        assert!(stopped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn cancelling_repair_waits_for_blocking_exit_before_cleaning_the_copy() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let repair_path = directory.path().join("repair.dem");
        let operation_path = repair_path.clone();
        let (source, cancellation) = AnalysisCancellation::channel();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (allow_exit_tx, allow_exit_rx) = std::sync::mpsc::channel();
        let task = tokio::spawn(run_cancellable_repair_task(
            cancellation,
            repair_path.clone(),
            move |parse_cancellation| {
                std::fs::write(&operation_path, b"partial repair").unwrap();
                let _ = entered_tx.send(());
                while !parse_cancellation.is_cancelled() {
                    std::thread::yield_now();
                }
                allow_exit_rx.recv().unwrap();
                Err::<(), _>(DemoError::Cancelled)
            },
        ));
        entered_rx.await.expect("repair entered");

        source.cancel();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            !task.is_finished(),
            "repair cancellation detached blocking work"
        );
        assert!(repair_path.exists());
        allow_exit_tx.send(()).unwrap();
        let error = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("repair stopped")
            .expect("repair bridge")
            .expect_err("repair cancelled");

        assert!(error.to_string().contains("cancelled"));
        assert!(
            !repair_path.exists(),
            "repair copy must be removed after exit"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cancelling_repair_surfaces_a_locked_copy_as_cleanup_debt() {
        use std::os::windows::fs::OpenOptionsExt as _;

        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_WRITE: u32 = 0x0000_0002;

        let directory = tempfile::tempdir().unwrap();
        let repair_path = directory.path().join("locked-repair.dem");
        let operation_path = repair_path.clone();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (source, cancellation) = AnalysisCancellation::channel();
        let task = tokio::spawn(run_cancellable_repair_task(
            cancellation,
            repair_path.clone(),
            move |_parse_cancellation| {
                std::fs::write(&operation_path, b"partial repair").unwrap();
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok::<_, DemoError>(())
            },
        ));
        entered_rx.await.expect("repair entered");
        let deletion_blocker = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&repair_path)
            .expect("lock repair copy against deletion");

        source.cancel();
        release_tx.send(()).unwrap();
        let error = task
            .await
            .expect("repair bridge")
            .expect_err("locked repair cleanup must be explicit");

        assert!(matches!(error, DomainError::CleanupFailed(_)));
        assert!(repair_path.exists());
        drop(deletion_blocker);
        std::fs::remove_file(repair_path).expect("test cleanup");
    }

    #[tokio::test]
    async fn panicking_repair_still_cleans_its_exact_copy_and_reports_cleanup_uncertainty() {
        let directory = tempfile::tempdir().unwrap();
        let repair_path = directory.path().join("panicking-repair.dem");
        let operation_path = repair_path.clone();

        let error = run_cancellable_repair_task(
            AnalysisCancellation::default(),
            repair_path.clone(),
            move |_parse_cancellation| -> Result<(), DemoError> {
                std::fs::write(&operation_path, b"partial repair").unwrap();
                panic!("repair panic fixture")
            },
        )
        .await
        .expect_err("repair panic must not look like an ordinary parser error");

        assert!(matches!(error, DomainError::CleanupFailed(_)));
        assert!(
            !repair_path.exists(),
            "repair panic path must still be cleaned"
        );
    }

    #[tokio::test]
    async fn replay_rejects_analysis_without_verified_tick_metadata() {
        let temporary = TempDir::new().expect("temporary directory");
        let storage = vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage");
        let now = Utc::now();
        let demo = DemoRecord {
            id: Uuid::new_v4(),
            path: temporary
                .path()
                .join("major-m1.dem")
                .to_string_lossy()
                .into_owned(),
            file_name: "major-m1.dem".to_owned(),
            display_name: "Major M1".to_owned(),
            source: "test".to_owned(),
            status: DemoStatus::Ready,
            map_name: Some("de_mirage".to_owned()),
            match_date: None,
            duration_seconds: Some(10.0),
            total_rounds: Some(1),
            team_a_name: Some("Team A".to_owned()),
            team_b_name: Some("Team B".to_owned()),
            team_a_score: Some(1),
            team_b_score: Some(0),
            player_names: vec!["FalleN".to_owned()],
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 1,
            created_at: now,
            updated_at: now,
        };
        storage.put_demo(demo.clone()).await.expect("persist demo");
        persist_completed_analysis(
            &storage,
            MatchAnalysis {
                demo_id: demo.id,
                map_name: "de_mirage".to_owned(),
                tick_rate: 64.0,
                duration_seconds: 10.0,
                verified_total_ticks: None,
                teams: Vec::new(),
                players: vec![PlayerStats {
                    steam_id: "76561197960690195".to_owned(),
                    spectator_slot: None,
                    name: "FalleN".to_owned(),
                    team: "A".to_owned(),
                    kills: 1,
                    deaths: 0,
                    assists: 0,
                    headshots: 0,
                    damage: 100,
                    adr: 100.0,
                    kill_death_ratio: 1.0,
                    score: 2,
                }],
                rounds: vec![RoundSummary {
                    number: 1,
                    start_tick: 100,
                    end_tick: 200,
                    winner: "A".to_owned(),
                    reason: String::new(),
                    team_a_score: 1,
                    team_b_score: 0,
                    events: vec![
                        TimelineEvent {
                            id: "round_start-100-0".to_owned(),
                            tick: 100,
                            seconds: 1.5625,
                            kind: EventKind::RoundStart,
                            actor: None,
                            target: None,
                            weapon: None,
                            headshot: false,
                            penetrated: false,
                            position: None,
                            detail: json!({}),
                        },
                        TimelineEvent {
                            id: "player_hurt-128-1".to_owned(),
                            tick: 128,
                            seconds: 2.0,
                            kind: EventKind::Damage,
                            actor: Some("enemy".to_owned()),
                            target: Some("76561197960690195".to_owned()),
                            weapon: Some("ak47".to_owned()),
                            headshot: false,
                            penetrated: false,
                            position: Some([12.0, 34.0, 5.0]),
                            detail: json!({
                                "health": 64,
                                "userteam": 3,
                                "target_name": "stale-event-name"
                            }),
                        },
                    ],
                }],
                highlights: Vec::new(),
            },
        )
        .await;
        let port = RuntimeAnalysisPort::new(
            storage,
            temporary.path().join("tasks"),
            temporary.path().join("replay-cache"),
        );

        let error = port
            .replay(demo)
            .await
            .expect_err("statistics events must not synthesize player snapshots");
        assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    }

    #[tokio::test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR, VIBE_CS_REAL_ANALYSIS_JSON, VIBE_CS_REAL_WORKER and VIBE_CS2_INSTALL"]
    async fn real_major_camera_preview_uses_the_production_round_worker_and_map() {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use tower::ServiceExt;
        let (storage, analysis, demo, worker) = real_major_fixture().await;
        storage
            .put_config(vibe_cs_domain::AppConfig {
                cs2_path: std::env::var("VIBE_CS2_INSTALL").unwrap(),
                ..vibe_cs_domain::AppConfig::default()
            })
            .await
            .unwrap();
        let directory = TempDir::new().unwrap();
        let runtime_analysis = Arc::new(RuntimeAnalysisPort::new_with_worker(
            storage.clone(),
            directory.path().join("tasks"),
            directory.path().join("replay-cache"),
            Some(worker),
        ));
        let assets = Arc::new(crate::RuntimeSourceAssetPort::new(
            storage.clone(),
            directory.path().join("map-geometry"),
        ));
        let camera = Arc::new(crate::RuntimeCameraPreviewPort::new(
            storage.clone(),
            runtime_analysis.clone(),
            assets,
        ));
        let app = vibe_cs_application::build_dispatcher(
            vibe_cs_application::AppState::new(storage, directory.path().to_path_buf())
                .with_camera_preview(camera)
                .with_analysis(runtime_analysis.clone()),
        );
        let highlight = analysis
            .highlights
            .iter()
            .find(|highlight| highlight.round == 20 && highlight.player_id == "76561197960690195")
            .unwrap();
        let mut previews = Vec::new();
        for style in [
            vibe_cs_domain::HlaeCameraStyle::Flyby,
            vibe_cs_domain::HlaeCameraStyle::Crane,
            vibe_cs_domain::HlaeCameraStyle::Pov,
        ] {
            let capture = vibe_cs_domain::RecordingRequest {
                id: None,
                demo_id: demo.id,
                highlight_id: (style != vibe_cs_domain::HlaeCameraStyle::Pov)
                    .then(|| highlight.id.clone()),
                player_id: highlight.player_id.clone(),
                title: "Real camera acceptance".to_owned(),
                start_tick: 160_800,
                end_tick: if style == vibe_cs_domain::HlaeCameraStyle::Pov {
                    highlight.end_tick
                } else {
                    161_310
                },
                pre_roll_seconds: 0.0,
                post_roll_seconds: 0.0,
                victim_pov: false,
                camera_style: style,
                presentation: None,
            };
            let start = Instant::now();
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/camera-preview")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::json!({"capture": capture}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
                .await
                .unwrap();
            assert!(
                status.is_success(),
                "camera preview {status}: {}",
                String::from_utf8_lossy(&bytes)
            );
            let preview: vibe_cs_application::CameraPreview =
                serde_json::from_slice(&bytes).unwrap();
            assert_eq!(preview.replay.demo_id, capture.demo_id);
            assert_eq!(preview.player_id, highlight.player_id);
            assert_eq!(preview.start_tick, capture.start_tick);
            assert_eq!(preview.end_tick, capture.end_tick);
            if style == vibe_cs_domain::HlaeCameraStyle::Pov {
                let source = runtime_analysis
                    .replay_from_run(preview.replay.producer_run_id)
                    .await
                    .unwrap();
                let captured = source
                    .frames
                    .iter()
                    .filter(|frame| {
                        frame.tick >= capture.start_tick.saturating_sub(16)
                            && frame.tick <= capture.end_tick + 16
                    })
                    .collect::<Vec<_>>();
                assert!(
                    captured
                        .windows(2)
                        .all(|pair| pair[1].tick - pair[0].tick <= 16)
                );
                assert!(
                    captured.last().unwrap().tick + 16 >= capture.end_tick,
                    "preview frames end at {}, but the valid capture ends at {}",
                    source.frames.last().unwrap().tick,
                    capture.end_tick
                );
                assert!(
                    preview.plan.is_none(),
                    "POV must not invent a generated campath"
                );
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!(
                                "/api/analysis-runs/{}/replay.bin",
                                preview.replay.producer_run_id
                            ))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert!(response.status().is_success());
                let scene = to_bytes(response.into_body(), 16 * 1024 * 1024)
                    .await
                    .unwrap();
                assert_eq!(&scene[..8], b"ARPL\x0e\0\x01\0");
                if let Ok(output) = std::env::var("VIBE_CAMERA_SCENE_OUTPUT") {
                    std::fs::write(output, &scene).unwrap();
                }
                eprintln!(
                    "production POV: exact-run scene {} bytes, no campath",
                    scene.len()
                );
                previews.push(serde_json::json!({"preview": preview, "inspection": null}));
                continue;
            }
            let plan = preview.plan.as_ref().unwrap();
            let inspection = plan.inspection();
            eprintln!(
                "production camera {style:?}: {} poses, adjusted={}, original intervals={}, remaining={}, {} ms",
                plan.samples.len(),
                plan.adjusted,
                inspection.original_issues.len(),
                inspection.issues.len(),
                start.elapsed().as_millis()
            );
            assert!(plan.geometry_unavailable.is_none());
            assert!(plan.adjusted);
            assert!(inspection.issues.is_empty(), "{inspection:?}");
            assert_eq!(plan.shot.start_tick, capture.start_tick);
            assert_eq!(plan.shot.end_tick, capture.end_tick);
            previews.push(serde_json::json!({"preview": preview, "inspection": inspection}));
        }
        if let Ok(output) = std::env::var("VIBE_CAMERA_API_OUTPUT") {
            std::fs::write(output, serde_json::to_vec_pretty(&previews).unwrap()).unwrap();
        }
    }

    async fn real_major_fixture() -> (
        vibe_cs_storage::Storage,
        MatchAnalysis,
        DemoRecord,
        DemoWorkerSidecar,
    ) {
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        let analysis: MatchAnalysis = serde_json::from_slice(
            &std::fs::read(std::env::var("VIBE_CS_REAL_ANALYSIS_JSON").unwrap()).unwrap(),
        )
        .unwrap();
        let path = PathBuf::from(std::env::var("VIBE_CS_REAL_DEMO_DIR").unwrap())
            .join("furia-vs-falcons-m1-mirage.dem");
        let now = Utc::now();
        let demo = DemoRecord {
            id: analysis.demo_id,
            path: path.to_string_lossy().into_owned(),
            file_name: "furia-vs-falcons-m1-mirage.dem".to_owned(),
            display_name: "Real replay acceptance".to_owned(),
            source: "test".to_owned(),
            status: DemoStatus::Ready,
            map_name: Some(analysis.map_name.clone()),
            match_date: None,
            duration_seconds: Some(analysis.duration_seconds),
            total_rounds: Some(21),
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: analysis
                .players
                .iter()
                .map(|player| player.name.clone())
                .collect(),
            remark: String::new(),
            content_sha256: Some(
                "04f26f0f092f24fd13e7939dc56e72a3783a61872500b97b09810ed5a2363697".to_owned(),
            ),
            file_size: 438_520_684,
            created_at: now,
            updated_at: now,
        };
        storage.put_demo(demo.clone()).await.unwrap();
        persist_completed_analysis(&storage, analysis.clone()).await;
        let worker_path = PathBuf::from(std::env::var("VIBE_CS_REAL_WORKER").unwrap());
        let worker = DemoWorkerSidecar::new(
            worker_path.clone(),
            hex::encode(Sha256::digest(std::fs::read(worker_path).unwrap())),
        )
        .unwrap();
        (storage, analysis, demo, worker)
    }

    #[tokio::test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR, VIBE_CS_REAL_ANALYSIS_JSON and VIBE_CS_REAL_WORKER"]
    async fn real_major_m1_whole_replay_is_dense_and_reuses_its_cache() {
        let (storage, analysis, demo, worker) = real_major_fixture().await;
        let round = analysis
            .rounds
            .iter()
            .find(|round| round.number == 20)
            .expect("real M1 round 20");
        let positioned_events = round
            .events
            .iter()
            .filter(|event| event.position.is_some())
            .count();
        let temporary = TempDir::new().expect("temporary replay cache");
        let task_dir = temporary.path().join("worker-tasks");
        let port = RuntimeAnalysisPort::new_with_worker(
            storage,
            task_dir.clone(),
            temporary.path().join("replay-cache"),
            Some(worker),
        );

        let started = Instant::now();
        let generated = port
            .replay(demo.clone())
            .await
            .expect("generate real replay");
        let generated_latency = started.elapsed();
        let started = Instant::now();
        let cached = port.replay(demo).await.expect("read cached real replay");
        let cached_latency = started.elapsed();
        let round_frames = generated
            .frames
            .iter()
            .filter(|frame| frame.tick >= round.start_tick && frame.tick <= round.end_tick)
            .collect::<Vec<_>>();
        let players = round_frames
            .iter()
            .flat_map(|frame| frame.players.iter().map(|player| player.name.as_str()))
            .collect::<BTreeSet<_>>();

        eprintln!(
            "M1 R20 replay: frames={}, players={:?}, positioned_events={}, total_frames={}, ticks={}-{}, generated_ms={}, hit_ms={}, cache_bytes={}",
            round_frames.len(),
            players,
            positioned_events,
            generated.frames.len(),
            generated.fidelity.start_tick,
            generated.fidelity.end_tick,
            generated_latency.as_millis(),
            cached_latency.as_millis(),
            generated.cache.bytes,
        );
        assert_eq!(generated.cache.state, ReplayCacheState::Generated);
        assert_eq!(cached.cache.state, ReplayCacheState::Hit);
        assert_eq!(generated.fidelity.mode, ReplayFidelityMode::Hybrid);
        assert!((generated.fidelity.tick_rate - analysis.tick_rate).abs() < f64::EPSILON);
        assert_eq!(cached.frames.len(), generated.frames.len());
        for (cached, generated) in cached.frames.iter().zip(&generated.frames) {
            assert!(
                cached == generated,
                "cached replay differs at tick {}",
                generated.tick
            );
        }
        assert_eq!(cached.fidelity, generated.fidelity);
        assert_eq!(generated.bullet_traces.len(), 349);
        assert_eq!(cached.bullet_traces, generated.bullet_traces);
        assert_eq!(generated.hurt_events.len(), 491);
        assert_eq!(generated.death_events.len(), 134);
        assert_eq!(generated.grenade_throw_events.len(), 453);
        assert_eq!(cached.hurt_events, generated.hurt_events);
        assert_eq!(cached.death_events, generated.death_events);
        assert_eq!(cached.grenade_throw_events, generated.grenade_throw_events);
        assert!(!task_dir.exists());
        assert_ne!(round_frames, [] as [&vibe_cs_domain::ReplayFrame; 0]);
        assert!(players.contains("FalleN"));
        assert!(players.contains("m0NESY"));
        assert!(positioned_events > 0);
        assert!(round_frames.len() > positioned_events);
        let field = generated
            .frames
            .iter()
            .flat_map(|frame| &frame.projectiles)
            .filter_map(|effect| effect.smoke_field.as_deref())
            .find(|field| field.len() > 10)
            .expect("native smoke keyframes");
        assert!(vibe_cs_domain::smoke_field_size(field).is_ok());
        assert!(field.iter().any(|step| !step.cells.is_empty()));
        assert!(generated.frames.iter().any(|frame| {
            frame.players.iter().any(|player| {
                player.inventory.as_ref().is_some_and(|inventory| {
                    inventory
                        .weapons
                        .iter()
                        .any(|weapon| !weapon.active && weapon.paint().is_some())
                })
            })
        }));
        assert!(
            generated
                .frames
                .iter()
                .flat_map(|frame| &frame.players)
                .any(|player| player.pitch.abs() > 0.01)
        );
    }

    #[tokio::test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR, VIBE_CS_REAL_ANALYSIS_JSON and VIBE_CS_REAL_WORKER"]
    async fn real_major_m1_round_20_dense_replay_is_exact_run_bound_and_cached() {
        let (storage, _, demo, worker) = real_major_fixture().await;
        let runs = storage.list_analysis_runs(demo.id).await.unwrap();
        let [run] = runs.as_slice() else {
            panic!("exactly one completed producer")
        };
        let run_id = run.id;
        let temporary = TempDir::new().expect("temporary runtime directories");
        let cache_dir = temporary.path().join("replay-cache");
        let port = RuntimeAnalysisPort::new_with_worker(
            storage,
            temporary.path().join("tasks"),
            cache_dir.clone(),
            Some(worker),
        );

        let first = port
            .replay_round(run_id, 20)
            .await
            .expect("generate exact selected-round replay");
        let second = port
            .replay_round(run_id, 20)
            .await
            .expect("read exact selected-round replay cache");

        assert!(
            first == second,
            "round cache preserves POV and combat event tables"
        );
        assert_eq!(first.metadata.producer_run_id, run_id);
        assert_eq!(first.metadata.round, 20);
        assert_eq!(first.metadata.start_tick, 156_234);
        assert_eq!(first.metadata.end_tick, 161_310);
        assert!(first.metadata.event_tick_count > 0);
        assert!(first.frames.len() >= 319);
        assert!(first.frames.iter().all(|frame| frame.players.len() == 10));
        assert_eq!(
            (
                first.hurt_events.len(),
                first.death_events.len(),
                first.grenade_throw_events.len()
            ),
            (14, 5, 14)
        );
        assert_eq!(
            std::fs::read_dir(cache_dir.join("rounds"))
                .expect("round cache directory")
                .filter_map(Result::ok)
                .count(),
            1
        );
    }

    #[tokio::test]
    #[ignore = "requires VIBE_CS_REAL_APP_DATA_DIR with a copied imported Major M1 analysis"]
    async fn real_major_m1_heatmap_keeps_round_20_killer_and_victim_evidence_distinct() {
        let data_dir = PathBuf::from(
            std::env::var("VIBE_CS_REAL_APP_DATA_DIR")
                .expect("VIBE_CS_REAL_APP_DATA_DIR points at a copied app-data directory"),
        );
        let demo_id = std::env::var("VIBE_CS_REAL_DEMO_ID")
            .unwrap_or_else(|_| "bc6043de-b77e-4f79-afcb-3193a40a3bf2".to_owned())
            .parse::<Uuid>()
            .expect("VIBE_CS_REAL_DEMO_ID is a UUID");
        let storage = vibe_cs_storage::Storage::open(data_dir.join("vibe-cs.db"))
            .await
            .expect("open copied desktop storage");
        let demo = storage
            .get_demo(demo_id)
            .await
            .expect("read real demo")
            .expect("imported real M1 demo");
        let temporary = TempDir::new().expect("temporary runtime directories");
        let port = RuntimeAnalysisPort::new(
            storage,
            temporary.path().join("tasks"),
            temporary.path().join("replay-cache"),
        );

        let points = port.heatmap(demo).await.expect("real heatmap evidence");
        let unique_ids = points
            .iter()
            .map(|point| point.id.as_str())
            .collect::<BTreeSet<_>>();
        let fallen_kill_ticks = points
            .iter()
            .filter(|point| {
                point.round == Some(20)
                    && point.kind == "kill"
                    && point.player_id.as_deref() == Some("76561197960690195")
            })
            .map(|point| point.tick)
            .collect::<BTreeSet<_>>();
        let round_death_ticks = points
            .iter()
            .filter(|point| point.round == Some(20) && point.kind == "death")
            .map(|point| point.tick)
            .collect::<BTreeSet<_>>();

        eprintln!(
            "M1 heatmap: points={}, R20 FalleN kills={}, R20 deaths={}",
            points.len(),
            fallen_kill_ticks.len(),
            round_death_ticks.len(),
        );
        assert_eq!(unique_ids.len(), points.len());
        assert!(points.iter().all(|point| {
            point.round.is_some()
                && point.x.is_finite()
                && point.y.is_finite()
                && point
                    .side
                    .as_deref()
                    .is_none_or(|side| matches!(side, "T" | "CT"))
        }));
        assert!(fallen_kill_ticks.len() >= 4);
        assert!(fallen_kill_ticks.is_subset(&round_death_ticks));
    }
}
