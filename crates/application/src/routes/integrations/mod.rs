use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{delete, get, post},
};
use serde::Deserialize;
use uuid::Uuid;
use vibe_cs_domain::{
    LlmConfig, MatchDownloadJob, MatchHistoryQuery as DomainMatchHistoryQuery, Page,
    SteamMatchRecord,
};

use crate::{
    ApiError, ApiJson, ApiQuery, ApiResult, AppState, LlmTestResult, MatchHistorySyncResult,
};

#[cfg(test)]
mod tests;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/match-history/matches", get(match_history))
        .route("/api/match-history/sync", post(match_history_sync))
        .route("/api/match-history/download", post(match_history_download))
        .route(
            "/api/match-history/downloads/active",
            get(match_history_active_downloads),
        )
        .route(
            "/api/match-history/download/{job_id}",
            delete(match_history_download_cancel),
        )
        .route("/api/llm/test", post(llm_test))
}

#[derive(Debug, Deserialize)]
struct MatchHistoryQuery {
    #[serde(default)]
    steam_id: Option<String>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default = "default_page")]
    page: u32,
    #[serde(default = "default_page_size")]
    page_size: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MatchHistoryDownloadRequest {
    match_id: String,
}

const fn default_page() -> u32 {
    1
}
const fn default_page_size() -> u32 {
    50
}

async fn match_history(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<MatchHistoryQuery>,
) -> ApiResult<Json<Page<SteamMatchRecord>>> {
    let request = DomainMatchHistoryQuery {
        steam_id: query.steam_id,
        search: query.search,
        page: Some(query.page.max(1)),
        page_size: Some(query.page_size.clamp(1, 200)),
    };
    Ok(Json(state.integrations.list_match_history(request).await?))
}

async fn match_history_sync(
    State(state): State<AppState>,
) -> ApiResult<Json<MatchHistorySyncResult>> {
    Ok(Json(state.integrations.sync_match_history().await?))
}

async fn match_history_download(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<MatchHistoryDownloadRequest>,
) -> ApiResult<Json<MatchDownloadJob>> {
    if request.match_id.trim().is_empty() {
        return Err(ApiError::invalid("match_id is required"));
    }
    Ok(Json(
        state
            .integrations
            .start_match_download(request.match_id)
            .await?,
    ))
}

async fn match_history_active_downloads(
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<MatchDownloadJob>>> {
    Ok(Json(
        state.integrations.list_active_match_downloads().await?,
    ))
}

async fn match_history_download_cancel(
    State(state): State<AppState>,
    AxumPath(job_id): AxumPath<String>,
) -> ApiResult<Json<MatchDownloadJob>> {
    let job_id =
        Uuid::parse_str(&job_id).map_err(|_| ApiError::invalid("job_id must be a UUID"))?;
    Ok(Json(
        state.integrations.cancel_match_download(job_id).await?,
    ))
}

async fn llm_test(
    State(state): State<AppState>,
    ApiJson(config): ApiJson<LlmConfig>,
) -> ApiResult<Json<LlmTestResult>> {
    Ok(Json(state.integrations.llm_test(config).await?))
}
