use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use uuid::Uuid;
use vibe_cs_domain::{AnalysisRunDetail, AnalysisRunStatus};

use crate::{ApiError, ApiResult, AppState, analysis_tasks::AnalysisTaskError};

mod runner;

#[cfg(test)]
mod tests;

use self::runner::start_analysis_run;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/demos/{id}/analysis-runs", post(start_analysis_run))
        .route(
            "/api/demos/{id}/analysis-runs/active",
            get(get_active_analysis_run),
        )
        .route("/api/analysis-runs/{id}", get(get_analysis_run))
        .route("/api/analysis-runs/{id}/cancel", post(cancel_analysis_run))
        .route(
            "/api/analysis-runs/{id}/result",
            get(get_analysis_run_result),
        )
        .route(
            "/api/analysis-runs/{id}/replay/rounds/{round}/replay.bin",
            get(get_analysis_run_round_replay),
        )
        .route(
            "/api/analysis-runs/{id}/replay.bin",
            get(get_analysis_run_replay),
        )
}

async fn cancel_analysis_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<AnalysisRunDetail>> {
    let run_id = parse_id(&id, "analysis run id")?;
    let detail = state
        .storage
        .get_analysis_run(run_id)
        .await?
        .ok_or_else(|| ApiError::not_found("analysis run"))?;
    if detail.run.status == AnalysisRunStatus::Cancelled {
        return Ok(Json(detail));
    }
    if detail.run.status.is_terminal() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "analysis_run_not_cancellable",
            "The analysis run is already terminal",
        ));
    }
    let waiter = state
        .analysis_tasks
        .request_cancel(run_id)
        .map_err(|error| {
            let (code, message) = match error {
                AnalysisTaskError::CommitInProgress => (
                    "analysis_commit_in_progress",
                    "The analysis result is already being committed",
                ),
                _ => (
                    "analysis_owner_unavailable",
                    "The active analysis run has no live owner",
                ),
            };
            ApiError::new(StatusCode::CONFLICT, code, message)
        })?;
    waiter.wait().await.map_err(|error| match error {
        AnalysisTaskError::CancellationCleanupFailed => ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "analysis_cancellation_cleanup_failed",
            "The analysis worker stopped with unresolved cleanup debt",
        ),
        _ => ApiError::new(
            StatusCode::CONFLICT,
            "analysis_owner_unavailable",
            "The analysis owner stopped before cancellation completed",
        ),
    })?;
    state
        .storage
        .get_analysis_run(run_id)
        .await?
        .map(sanitize_analysis_run_detail)
        .map(Json)
        .ok_or_else(|| ApiError::not_found("analysis run"))
}

fn sanitize_analysis_run_detail(mut detail: AnalysisRunDetail) -> AnalysisRunDetail {
    if let Some(error) = detail.run.error.as_mut() {
        *error = crate::sanitize_verbatim_paths(error);
    }
    for event in &mut detail.events {
        if let Some(text) = event.detail.as_mut() {
            *text = crate::sanitize_verbatim_paths(text);
        }
    }
    detail
}

async fn get_analysis_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<AnalysisRunDetail>> {
    let run_id = parse_id(&id, "analysis run id")?;
    state
        .storage
        .get_analysis_run(run_id)
        .await?
        .map(sanitize_analysis_run_detail)
        .map(Json)
        .ok_or_else(|| ApiError::not_found("analysis run"))
}

async fn get_active_analysis_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<AnalysisRunDetail>> {
    let demo_id = parse_id(&id, "demo id")?;
    state
        .storage
        .get_active_analysis_run(demo_id)
        .await?
        .map(sanitize_analysis_run_detail)
        .map(Json)
        .ok_or_else(|| ApiError::not_found("active analysis run"))
}

async fn get_analysis_run_result(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<vibe_cs_domain::MatchAnalysis>> {
    let run_id = parse_id(&id, "analysis run id")?;
    state
        .storage
        .get_analysis_for_run(run_id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("analysis run result"))
}

async fn get_analysis_run_round_replay(
    State(state): State<AppState>,
    AxumPath((id, round)): AxumPath<(String, String)>,
) -> ApiResult<Response> {
    const MAXIMUM_ROUND_REPLAY_BYTES: usize = 128 * 1024 * 1024;
    let run_id = parse_id(&id, "analysis run id")?;
    let round = round.parse::<u32>().map_err(|_| {
        ApiError::invalid("analysis replay round must be a positive integer".to_owned())
    })?;
    if round == 0 {
        return Err(ApiError::invalid(
            "analysis replay round must be a positive integer".to_owned(),
        ));
    }
    let artifact = state.analysis.replay_round(run_id, round).await?;
    let payload = rmp_serde::to_vec_named(&artifact).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "round_replay_serialization_failed",
            error.to_string(),
        )
    })?;
    if payload.len() > MAXIMUM_ROUND_REPLAY_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "round_replay_too_large",
            "The selected-round replay exceeds the response budget",
        ));
    }
    let payload_len = u32::try_from(payload.len()).map_err(|_| {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "round_replay_too_large",
            "The selected-round replay exceeds the response budget",
        )
    })?;
    let mut body = Vec::with_capacity(12 + payload.len());
    body.extend_from_slice(b"RRPL");
    body.extend_from_slice(&vibe_cs_domain::ROUND_REPLAY_WIRE_VERSION.to_le_bytes());
    body.extend_from_slice(&0_u16.to_le_bytes());
    body.extend_from_slice(&payload_len.to_le_bytes());
    body.extend_from_slice(&payload);
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.vibe-cs.round-replay"),
    );
    Ok(response)
}

async fn get_analysis_run_replay(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Response> {
    let run_id = parse_id(&id, "analysis run id")?;
    let body = state.analysis.replay_binary_from_run(run_id).await?;
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.vibe-cs.replay"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

pub(super) fn parse_id(value: &str, label: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(value).map_err(|_| ApiError::invalid(format!("{label} must be a UUID")))
}
