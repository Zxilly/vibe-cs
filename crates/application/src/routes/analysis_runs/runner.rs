use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::IntoResponse,
};
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRun, AnalysisRunStatus, DomainError, JobFailureCode,
    MatchAnalysis,
};

use crate::{
    AnalysisCancellation, AnalysisProgressReporter, ApiError, ApiResult, AppState,
    analysis_tasks::{AnalysisTaskError, AnalysisTaskOwner},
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
    let (accepted_sender, accepted_receiver) = tokio::sync::oneshot::channel();
    tokio::spawn(supervise_analysis_start(state, demo_id, accepted_sender));
    let run = accepted_receiver.await.map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "analysis_start_failed",
            "The analysis owner stopped before accepting the run",
        )
    })??;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

async fn supervise_analysis_start(
    state: AppState,
    demo_id: Uuid,
    accepted: tokio::sync::oneshot::Sender<Result<AnalysisRun, ApiError>>,
) {
    let claim = match state.storage.start_analysis_run(demo_id).await {
        Ok(claim) => claim,
        Err(error) => {
            let _ = accepted.send(Err(error.into()));
            return;
        }
    };
    let run = claim.run.clone();
    let created = claim.created;
    if !created {
        let response = if state.analysis_tasks.has_owner(run.id) {
            Ok(run)
        } else {
            Err(ApiError::new(
                StatusCode::CONFLICT,
                "analysis_owner_unavailable",
                "The active analysis run has no live owner",
            ))
        };
        let _ = accepted.send(response);
        return;
    }
    let Ok(owner) = state.analysis_tasks.register(run.id) else {
        let _ = accepted.send(Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "analysis_owner_registration_failed",
            "The analysis owner could not be registered",
        )));
        return;
    };
    let _ = accepted.send(Ok(run.clone()));

    let cancellation = owner.cancellation();
    let worker_state = state.clone();
    let worker =
        tokio::spawn(async move { run_analysis(&worker_state, claim, cancellation).await });
    let prepared = match worker.await {
        Ok(result) => result,
        Err(error) => Err(DomainError::CleanupFailed(format!(
            "analysis background task stopped without a cleanup acknowledgement: {error}"
        ))),
    };
    settle_analysis_run(&state, run.id, owner, prepared).await;
}

async fn settle_analysis_run(
    state: &AppState,
    run_id: Uuid,
    owner: AnalysisTaskOwner,
    prepared: Result<(MatchAnalysis, AnalysisInputFingerprint), DomainError>,
) {
    match owner.try_begin_commit() {
        Err(AnalysisTaskError::CancellationRequested) => {
            if let Err(DomainError::CleanupFailed(error)) = &prepared {
                terminalize_owner_failure(
                    state,
                    run_id,
                    format!("analysis cancellation cleanup failed: {error}"),
                    // Cancelled, but something this run wrote is still on disk.
                    // `Cancelled` would read as a clean stop and would offer a
                    // retry that walks into the same leftover state.
                    JobFailureCode::Unknown,
                )
                .await;
                owner.finish_cancellation_cleanup_failed();
                return;
            }
            match terminalize_owner_cancellation(state, run_id).await {
                Ok(run) => {
                    owner.finish_cancelled(run);
                    state.events.publish("analysis", "cancelled", Some(run_id));
                }
                Err(error) => {
                    tracing::warn!(%run_id, %error, "analysis cancellation could not be terminalized");
                }
            }
        }
        Ok(()) => {
            match prepared {
                Ok((analysis, observed_source_fingerprint_after_parse)) => {
                    match state
                        .storage
                        .complete_analysis_run(
                            run_id,
                            analysis,
                            observed_source_fingerprint_after_parse,
                        )
                        .await
                    {
                        Ok(_) => {
                            state.events.publish("analysis", "completed", Some(run_id));
                        }
                        Err(error) => {
                            // The parse succeeded and the write did not.
                            let code = error.failure_code();
                            terminalize_owner_failure(
                                state,
                                run_id,
                                crate::sanitize_verbatim_paths(&error.to_string()),
                                code,
                            )
                            .await;
                        }
                    }
                }
                Err(error) => {
                    let code = JobFailureCode::from(&error);
                    terminalize_owner_failure(
                        state,
                        run_id,
                        crate::sanitize_verbatim_paths(&error.to_string()),
                        code,
                    )
                    .await;
                }
            }
            owner.finish_terminal();
        }
        Err(error) => {
            tracing::warn!(%run_id, ?error, "analysis owner lost terminal arbitration");
        }
    }
}

async fn terminalize_owner_cancellation(
    state: &AppState,
    run_id: Uuid,
) -> Result<AnalysisRun, DomainError> {
    const INITIAL_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(100);
    const MAX_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
    let mut retry_delay = INITIAL_RETRY_DELAY;
    loop {
        match state.storage.get_analysis_run(run_id).await {
            Ok(Some(detail)) if detail.run.status == AnalysisRunStatus::Cancelled => {
                return Ok(detail.run);
            }
            Ok(Some(detail)) if detail.run.status.is_terminal() => {
                return Err(DomainError::Conflict(
                    "analysis run reached another terminal state before cancellation".to_owned(),
                ));
            }
            Ok(Some(_)) => {}
            Ok(None) => return Err(DomainError::NotFound("analysis run".to_owned())),
            Err(error) if !error.is_transient() => {
                return Err(DomainError::Internal(format!(
                    "analysis cancellation persistence is permanently unavailable: {error}"
                )));
            }
            Err(error) => {
                tracing::warn!(
                    %run_id,
                    %error,
                    retry_delay_ms = retry_delay.as_millis(),
                    "retrying analysis cancellation inspection"
                );
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay.saturating_mul(2).min(MAX_RETRY_DELAY);
                continue;
            }
        }
        match state.storage.cancel_analysis_run(run_id).await {
            Ok(run) => return Ok(run),
            Err(vibe_cs_storage::StorageError::Domain(error)) => return Err(error),
            Err(error) if !error.is_transient() => {
                return Err(DomainError::Internal(format!(
                    "analysis cancellation persistence is permanently unavailable: {error}"
                )));
            }
            Err(error) => {
                tracing::warn!(
                    %run_id,
                    %error,
                    retry_delay_ms = retry_delay.as_millis(),
                    "retrying analysis cancellation persistence"
                );
            }
        }
        tokio::time::sleep(retry_delay).await;
        retry_delay = retry_delay.saturating_mul(2).min(MAX_RETRY_DELAY);
    }
}

async fn terminalize_owner_failure(
    state: &AppState,
    run_id: Uuid,
    message: String,
    code: JobFailureCode,
) {
    const INITIAL_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(100);
    const MAX_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
    let mut attempt = 0_u64;
    let mut retry_delay = INITIAL_RETRY_DELAY;
    loop {
        attempt = attempt.saturating_add(1);
        match state.storage.get_analysis_run(run_id).await {
            Ok(Some(detail)) if detail.run.status.is_terminal() => return,
            Ok(Some(_)) => {}
            Ok(None) => {
                tracing::warn!(%run_id, "analysis run disappeared before failure reconciliation");
                return;
            }
            Err(error) if !error.is_transient() => {
                tracing::error!(
                    %run_id,
                    %error,
                    "analysis failure reconciliation stopped at a permanent storage health boundary"
                );
                return;
            }
            Err(error) => {
                tracing::warn!(
                    %run_id,
                    %error,
                    attempt,
                    retry_delay_ms = retry_delay.as_millis(),
                    "unable to inspect analysis run before failure reconciliation"
                );
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay.saturating_mul(2).min(MAX_RETRY_DELAY);
                continue;
            }
        }
        match state
            .storage
            .fail_analysis_run(run_id, message.clone(), code)
            .await
        {
            Ok(_) => {
                state.events.publish("analysis", "failed", Some(run_id));
                return;
            }
            Err(error) if !error.is_transient() => {
                tracing::error!(
                    %run_id,
                    %error,
                    "analysis failure persistence stopped at a permanent storage health boundary"
                );
                return;
            }
            Err(error) => {
                tracing::warn!(
                    %run_id,
                    %error,
                    attempt,
                    retry_delay_ms = retry_delay.as_millis(),
                    "retrying analysis failure persistence"
                );
            }
        }
        tokio::time::sleep(retry_delay).await;
        retry_delay = retry_delay.saturating_mul(2).min(MAX_RETRY_DELAY);
    }
}

async fn run_analysis(
    state: &AppState,
    claim: vibe_cs_storage::AnalysisRunClaim,
    cancellation: AnalysisCancellation,
) -> Result<(MatchAnalysis, AnalysisInputFingerprint), DomainError> {
    let run_id = claim.run.id;
    ensure_not_cancelled(&cancellation)?;
    let initial = state
        .analysis
        .validate_input(claim.demo.clone(), cancellation.clone())
        .await?;
    ensure_not_cancelled(&cancellation)?;
    state
        .storage
        .bind_analysis_run_input(run_id, initial)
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
    state
        .storage
        .mark_analysis_input_revalidation_started(run_id)
        .await
        .map_err(storage_domain_error)?;
    ensure_not_cancelled(&cancellation)?;
    let observed_source_fingerprint_after_parse = state
        .analysis
        .validate_input(claim.demo, cancellation.clone())
        .await?;
    ensure_not_cancelled(&cancellation)?;
    state
        .storage
        .mark_analysis_projection_started(run_id)
        .await
        .map_err(storage_domain_error)?;
    ensure_not_cancelled(&cancellation)?;
    Ok((analysis, observed_source_fingerprint_after_parse))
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
