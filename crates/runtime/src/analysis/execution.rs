use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use tokio::sync::OwnedSemaphorePermit;
use uuid::Uuid;
use vibe_cs_application::{AnalysisCancellation, AnalysisProgressReporter};
use vibe_cs_demo::worker_protocol::WorkerRequest;
use vibe_cs_demo::{
    DemoError, ParseCancellation, create_terminal_tail_repair_copy_cancellable,
    run_with_parser_stack,
};
use vibe_cs_domain::{DemoRecord, DomainError, MatchAnalysis};

use super::{DemoWorkerSidecar, RuntimeAnalysisPort, map_demo_error};

pub(super) const ANALYSIS_TIMEOUT: Duration = Duration::from_mins(12);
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

impl RuntimeAnalysisPort {
    pub(super) async fn analyze_inner(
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

    pub(super) async fn acquire_analysis_permit(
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

    pub(super) async fn analyze_with_worker(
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

pub(super) async fn run_cancellable_demo_task<T, F>(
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
    let mut task = tokio::task::spawn_blocking(move || {
        run_with_parser_stack(|| operation(operation_cancellation))
    });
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

pub(super) async fn run_cancellable_repair_task<T, F>(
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

pub(super) async fn await_in_process_analysis<F>(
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

pub(super) fn should_attempt_terminal_tail_recovery(error: &DomainError) -> bool {
    matches!(
        error,
        DomainError::InvalidInput(message) if message.starts_with("demo parser failed:")
    )
}
