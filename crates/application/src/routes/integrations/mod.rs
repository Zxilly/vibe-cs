use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiJson, ApiQuery, ApiResult, AppState};

#[cfg(test)]
mod tests;

const MAXIMUM_GSI_PAYLOAD_BYTES: usize = 512 * 1024;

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
            get(match_history_download_status).delete(match_history_download_cancel),
        )
        .route(
            "/api/match-history/credentials",
            axum::routing::delete(match_history_disconnect),
        )
        .route("/api/match-history/test", post(match_history_test))
        .route("/api/llm/status", get(llm_status))
        .route("/api/llm/test", post(llm_test))
        .route(
            "/api/gsi/cs2",
            post(gsi_ingest).layer(DefaultBodyLimit::max(MAXIMUM_GSI_PAYLOAD_BYTES)),
        )
        .route("/api/gsi/status", get(gsi_status))
        .route("/api/playback/status", get(playback_status))
        .route("/api/gsi/install", post(gsi_install))
        .route("/api/gsi/remove", post(gsi_remove))
        .route("/api/config-backup/status", get(recovery_status))
        .route("/api/config-backup/restore", post(recovery_restore))
}

pub(crate) fn gsi_router() -> Router<AppState> {
    Router::new().route(
        "/api/gsi/cs2",
        post(gsi_ingest).layer(DefaultBodyLimit::max(MAXIMUM_GSI_PAYLOAD_BYTES)),
    )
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

const fn default_page() -> u32 {
    1
}
const fn default_page_size() -> u32 {
    50
}

async fn match_history(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<MatchHistoryQuery>,
) -> ApiResult<Json<Value>> {
    let request = json!({
        "steam_id": query.steam_id,
        "search": query.search,
        "page": query.page.max(1),
        "page_size": query.page_size.clamp(1, 200),
    });
    Ok(Json(
        state.integrations.request("match_history", request).await?,
    ))
}

async fn match_history_sync(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("match_history_sync", Value::Null)
            .await?,
    ))
}

async fn match_history_test(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("match_history_test", request)
            .await?,
    ))
}

async fn match_history_download(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let match_id = request
        .get("match_id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::invalid("match_id is required"))?;
    Ok(Json(
        state
            .integrations
            .request("match_history_download", json!({ "match_id": match_id }))
            .await?,
    ))
}

async fn match_history_download_status(
    State(state): State<AppState>,
    AxumPath(job_id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("match_history_download_status", json!({ "job_id": job_id }))
            .await?,
    ))
}

async fn match_history_active_downloads(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("match_history_downloads_active", Value::Null)
            .await?,
    ))
}

async fn match_history_download_cancel(
    State(state): State<AppState>,
    AxumPath(job_id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("match_history_download_cancel", json!({ "job_id": job_id }))
            .await?,
    ))
}

async fn match_history_disconnect(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("match_history_disconnect", Value::Null)
            .await?,
    ))
}

async fn llm_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    ensure_llm_configured(&state).await?;
    Ok(Json(
        state
            .integrations
            .request("llm_status", Value::Null)
            .await?,
    ))
}

async fn llm_test(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(state.integrations.request("llm_test", request).await?))
}

async fn gsi_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("gsi_status", Value::Null)
            .await?,
    ))
}

async fn playback_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("demo_playback_status", Value::Null)
            .await?,
    ))
}

async fn gsi_ingest(
    State(state): State<AppState>,
    ApiJson(mut request): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let timestamp = authenticate_gsi_payload(&state, &mut request)?;
    let mut last_timestamp = state.gsi_last_timestamp.try_lock().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "gsi_busy",
            "A previous GSI update is still being processed",
        )
    })?;
    if timestamp.is_some_and(|timestamp| {
        last_timestamp.is_some_and(|last_timestamp| timestamp < last_timestamp)
    }) {
        return Ok(Json(json!({ "accepted": false, "stale": true })));
    }
    let response = state.integrations.request("gsi_ingest", request).await?;
    if let Some(timestamp) = timestamp {
        *last_timestamp = Some(last_timestamp.map_or(timestamp, |current| current.max(timestamp)));
    }
    Ok(Json(response))
}

async fn gsi_install(
    State(state): State<AppState>,
    ApiJson(mut request): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let object = request
        .as_object_mut()
        .ok_or_else(|| ApiError::invalid("GSI installation request must be a JSON object"))?;
    object.insert(
        "token".to_owned(),
        Value::String(state.gsi_token().to_owned()),
    );
    Ok(Json(
        state.integrations.request("gsi_install", request).await?,
    ))
}

async fn gsi_remove(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        state.integrations.request("gsi_remove", request).await?,
    ))
}

async fn recovery_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("config_backup_status", Value::Null)
            .await?,
    ))
}

async fn recovery_restore(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        state
            .integrations
            .request("config_backup_restore", request)
            .await?,
    ))
}

async fn ensure_llm_configured(state: &AppState) -> ApiResult<()> {
    let config = state.storage.get_config().await?.unwrap_or_default();
    if config.llm.provider.trim().is_empty()
        || config.llm.model.trim().is_empty()
        || config.llm.api_key.trim().is_empty()
    {
        return Err(ApiError::dependency("LLM provider"));
    }
    Ok(())
}

fn authenticate_gsi_payload(state: &AppState, request: &mut Value) -> ApiResult<Option<i64>> {
    let object = request
        .as_object_mut()
        .ok_or_else(|| ApiError::invalid("GSI payload must be a JSON object"))?;
    let supplied_token = object
        .get("auth")
        .and_then(|auth| auth.get("token"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !constant_time_token_eq(supplied_token.as_bytes(), state.gsi_token().as_bytes()) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_gsi_token",
            "GSI payload authentication failed",
        ));
    }
    object.remove("auth");
    let app_id = object
        .get("provider")
        .and_then(|provider| provider.get("appid"))
        .and_then(Value::as_u64);
    if app_id != Some(730) {
        return Err(ApiError::invalid(
            "GSI payload must identify the CS2 application",
        ));
    }
    Ok(object
        .get("provider")
        .and_then(|provider| provider.get("timestamp"))
        .and_then(Value::as_i64))
}

fn constant_time_token_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}
