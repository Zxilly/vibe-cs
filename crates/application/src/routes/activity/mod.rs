mod projection;
mod types;

#[cfg(test)]
mod tests_projection;
#[cfg(test)]
mod tests_routes;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use uuid::Uuid;
use vibe_cs_domain::SteamConfig;
use vibe_cs_integrations::is_steam_id;
use vibe_cs_storage::{ActivityKind as StoredActivityKind, ActivityQuery as StoredActivityQuery};

use crate::{ApiError, ApiQuery, ApiResult, AppState};

use self::{
    projection::activity_item,
    types::{
        ActivityFeed, ActivityItem, ActivityKindFilter, ActivityQuery, ActivityStateFilter,
        ActivitySummary, ClearActivitiesRequest, ClearActivitiesResponse, ClearableActivityState,
    },
};

const DEFAULT_PAGE_SIZE: u32 = 50;
const MAXIMUM_PAGE_SIZE: u32 = 100;
const MAXIMUM_PAGE: u32 = 10_000;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/activities", get(list_activities))
        .route("/api/activities/clear", post(clear_activities))
        .route(
            "/api/activities/{kind}/{id}",
            get(get_activity).delete(dismiss_activity),
        )
}

async fn list_activities(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<ActivityQuery>,
) -> ApiResult<Json<ActivityFeed>> {
    let page = query.page.unwrap_or(1);
    let page_size = query.page_size.unwrap_or(DEFAULT_PAGE_SIZE);
    validate_activity_query(&query, page, page_size)?;
    let page_result = state
        .storage
        .query_activities(StoredActivityQuery {
            project_id: query.project_id,
            search: query.search,
            kind: query.kind.map(ActivityKindFilter::stored),
            state: query.state.map(ActivityStateFilter::stored),
            page,
            page_size,
        })
        .await?;
    let config = state.storage.get_config().await?.unwrap_or_default();
    let retry_account = valid_steam_download_account(&config.steam);
    let materializing = state.recording_materializations.lock().await;
    let items = page_result
        .items
        .into_iter()
        .map(|source| activity_item(source, retry_account, &materializing))
        .collect();
    let summary = ActivitySummary {
        total: page_result.summary.total,
        active: page_result.summary.active,
        failed: page_result.summary.failed,
        completed: page_result.summary.completed,
        cancelled: page_result.summary.cancelled,
    };
    Ok(Json(ActivityFeed {
        items,
        total: page_result.total,
        page,
        page_size,
        summary,
    }))
}

async fn get_activity(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
) -> ApiResult<Json<ActivityItem>> {
    let kind = parse_activity_kind(&kind)?;
    let parsed_id =
        Uuid::parse_str(&id).map_err(|_| ApiError::invalid("activity job id must be a UUID"))?;
    if parsed_id.to_string() != id {
        return Err(ApiError::invalid(
            "activity job id must be a canonical lowercase UUID",
        ));
    }
    let source = state
        .storage
        .get_activity(kind, parsed_id)
        .await?
        .ok_or_else(|| ApiError::not_found("activity"))?;
    let config = state.storage.get_config().await?.unwrap_or_default();
    let materializing = state.recording_materializations.lock().await;
    Ok(Json(activity_item(
        source,
        valid_steam_download_account(&config.steam),
        &materializing,
    )))
}

async fn dismiss_activity(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let parsed_kind = parse_activity_kind(&kind)?;
    let parsed_id =
        Uuid::parse_str(&id).map_err(|_| ApiError::invalid("activity job id must be a UUID"))?;
    if parsed_id.to_string() != id {
        return Err(ApiError::invalid(
            "activity job id must be a canonical lowercase UUID",
        ));
    }
    let dismissed = state
        .storage
        .dismiss_activity(parsed_kind.as_str(), parsed_id)
        .await?;
    if !dismissed {
        return Err(ApiError::not_found("activity"));
    }
    state
        .events
        .publish("activity", "dismissed", Some(parsed_id));
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_activities(
    State(state): State<AppState>,
    body: Bytes,
) -> ApiResult<Json<ClearActivitiesResponse>> {
    let request = if body.iter().all(u8::is_ascii_whitespace) {
        ClearActivitiesRequest::default()
    } else {
        serde_json::from_slice::<ClearActivitiesRequest>(&body)
            .map_err(|error| ApiError::invalid(error.to_string()))?
    };
    let cleared = state
        .storage
        .clear_terminal_activities(request.state.map(ClearableActivityState::as_str))
        .await?;
    state.events.publish("activity", "cleared", None);
    Ok(Json(ClearActivitiesResponse { cleared }))
}

fn parse_activity_kind(value: &str) -> ApiResult<StoredActivityKind> {
    match value {
        "recording" => Ok(StoredActivityKind::Recording),
        "export" => Ok(StoredActivityKind::Export),
        "download" => Ok(StoredActivityKind::Download),
        "analysis" => Ok(StoredActivityKind::Analysis),
        _ => Err(ApiError::invalid("activity kind is invalid")),
    }
}

fn valid_steam_download_account(config: &SteamConfig) -> Option<&str> {
    let valid_web_api_key = config.web_api_key.len() == 32
        && config
            .web_api_key
            .bytes()
            .all(|character| character.is_ascii_hexdigit());
    (is_steam_id(&config.steam_id) && valid_web_api_key).then_some(config.steam_id.as_str())
}

fn validate_activity_query(query: &ActivityQuery, page: u32, page_size: u32) -> ApiResult<()> {
    if !(1..=MAXIMUM_PAGE).contains(&page) {
        return Err(ApiError::invalid(format!(
            "activity page must be between 1 and {MAXIMUM_PAGE}"
        )));
    }
    if !(1..=MAXIMUM_PAGE_SIZE).contains(&page_size) {
        return Err(ApiError::invalid(format!(
            "activity page_size must be between 1 and {MAXIMUM_PAGE_SIZE}"
        )));
    }
    if query
        .search
        .as_deref()
        .is_some_and(|search| search.chars().count() > 128)
    {
        return Err(ApiError::invalid(
            "activity search must contain at most 128 characters",
        ));
    }
    Ok(())
}
