use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::IntoResponse,
};
use uuid::Uuid;
use vibe_cs_domain::{AnalysisInputFingerprint, DomainError, JobFailureCode, MatchAnalysis};

use crate::{
    AnalysisCancellation, AnalysisProgressReporter, ApiError, ApiResult, AppState,
    analysis_tasks::AnalysisTaskGuard,
};

use super::parse_id;

#[derive(Debug)]
struct PersistedAnalysisProgress {
    storage: vibe_cs_storage::Storage,
    run_id: Uuid,
}

#[async_trait]
impl AnalysisProgressReporter for PersistedAnalysisProgress {
    async fn parser_started(&self) -> Result<(), DomainError> {
        self.storage
            .mark_analysis_parser_started(self.run_id)
            .await
            .map(|_| ())
            .map_err(|error| DomainError::Internal(error.to_string()))
    }
}

pub(super) async fn start_analysis_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<impl IntoResponse> {
    let demo_id = parse_id(&id, "demo id")?;
    let claim = state.storage.start_analysis_run(demo_id).await?;
    let run = claim.run.clone();
    if !claim.created {
        if state.analysis_tasks.has_owner(run.id) {
            return Ok((StatusCode::ACCEPTED, Json(run)));
        }
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "analysis_owner_unavailable",
            "The active analysis run has no live owner",
        ));
    }
    let Some(guard) = state.analysis_tasks.register(run.id) else {
        return Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "analysis_owner_registration_failed",
            "The analysis owner could not be registered",
        ));
    };
    tokio::spawn(execute_analysis_task(state, claim, guard));
    Ok((StatusCode::ACCEPTED, Json(run)))
}

async fn execute_analysis_task(
    state: AppState,
    claim: vibe_cs_storage::AnalysisRunClaim,
    guard: AnalysisTaskGuard,
) {
    let run_id = claim.run.id;
    let cancellation = guard.cancellation();
    let worker_state = state.clone();
    let prepared =
        match tokio::spawn(async move { run_analysis(&worker_state, claim, cancellation).await })
            .await
        {
            Ok(result) => result,
            Err(error) => Err(DomainError::CleanupFailed(format!(
                "analysis background task stopped without a cleanup acknowledgement: {error}"
            ))),
        };
    settle_analysis_run(&state, run_id, &guard, prepared).await;
    drop(guard);
}

async fn settle_analysis_run(
    state: &AppState,
    run_id: Uuid,
    guard: &AnalysisTaskGuard,
    prepared: Result<(MatchAnalysis, AnalysisInputFingerprint), DomainError>,
) {
    if guard.cancellation().is_cancelled() {
        if let Err(DomainError::CleanupFailed(error)) = &prepared {
            let message = crate::sanitize_verbatim_paths(&format!(
                "analysis cancellation cleanup failed: {error}"
            ));
            if let Err(storage_error) = state
                .storage
                .fail_analysis_run(run_id, message, JobFailureCode::Unknown)
                .await
            {
                tracing::error!(%run_id, %storage_error, "failed to persist analysis cancellation cleanup failure");
            }
            return;
        }
        if let Err(error) = state.storage.cancel_analysis_run(run_id).await {
            tracing::warn!(%run_id, %error, "analysis cancellation could not be persisted");
        }
        return;
    }

    match prepared {
        Ok((analysis, fingerprint)) => {
            if let Err(error) = state
                .storage
                .complete_analysis_run(run_id, analysis, fingerprint)
                .await
            {
                let code = error.failure_code();
                let message = crate::sanitize_verbatim_paths(&error.to_string());
                if let Err(fail_error) =
                    state.storage.fail_analysis_run(run_id, message, code).await
                {
                    tracing::error!(%run_id, %fail_error, "failed to persist analysis completion failure");
                }
            }
        }
        Err(error) => {
            let code = JobFailureCode::from(&error);
            let message = crate::sanitize_verbatim_paths(&error.to_string());
            if let Err(fail_error) = state.storage.fail_analysis_run(run_id, message, code).await {
                tracing::error!(%run_id, %fail_error, "failed to persist analysis failure");
            }
        }
    }
}

async fn run_analysis(
    state: &AppState,
    claim: vibe_cs_storage::AnalysisRunClaim,
    cancellation: AnalysisCancellation,
) -> Result<(MatchAnalysis, AnalysisInputFingerprint), DomainError> {
    let run_id = claim.run.id;
    ensure_not_cancelled(&cancellation)?;
    let before_metadata = tokio::fs::metadata(&claim.demo.path)
        .await
        .ok()
        .map(|metadata| (metadata.len(), metadata.modified().ok()));
    let initial = state
        .analysis
        .validate_input(claim.demo.clone(), cancellation.clone())
        .await?;
    ensure_not_cancelled(&cancellation)?;
    state
        .storage
        .bind_analysis_run_input(run_id, initial.clone())
        .await
        .map_err(storage_domain_error)?;
    ensure_not_cancelled(&cancellation)?;
    let progress: Arc<dyn AnalysisProgressReporter> = Arc::new(PersistedAnalysisProgress {
        storage: state.storage.clone(),
        run_id,
    });
    let analysis = state
        .analysis
        .analyze(claim.demo.clone(), progress, cancellation.clone())
        .await?;
    ensure_not_cancelled(&cancellation)?;
    if let Some((before_len, before_modified)) = before_metadata {
        let after = tokio::fs::metadata(&claim.demo.path)
            .await
            .map_err(|error| {
                DomainError::NotFound(format!(
                    "demo file became unavailable during analysis: {error}"
                ))
            })?;
        if after.len() != before_len || after.modified().ok() != before_modified {
            return Err(DomainError::Conflict(
                "demo file changed while analysis was running".to_owned(),
            ));
        }
    }
    state
        .storage
        .mark_analysis_projection_started(run_id)
        .await
        .map_err(storage_domain_error)?;
    ensure_not_cancelled(&cancellation)?;
    Ok((analysis, initial))
}

pub(super) fn ensure_not_cancelled(cancellation: &AnalysisCancellation) -> Result<(), DomainError> {
    if cancellation.is_cancelled() {
        Err(DomainError::Conflict(
            "analysis_cancelled_by_user".to_owned(),
        ))
    } else {
        Ok(())
    }
}

fn storage_domain_error(error: vibe_cs_storage::StorageError) -> DomainError {
    match error {
        vibe_cs_storage::StorageError::Domain(error) => error,
        other => DomainError::Internal(other.to_string()),
    }
}
