use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    DemoMetadata, DemoMetadataBatchUpdate, DemoMetadataUpdate, DemoPatch, DemoQuery, DemoRecord,
    DemoStatus, Page, ReviewMetadataUpdate, ReviewTag, ReviewTagCreate, RoundReviewMetadata,
};

use crate::{ApiError, ApiJson, ApiQuery, ApiResult, AppState};

use super::{
    catalog_path, parse_demo_sort, parse_id, parse_match_source, parse_status, validate_demo_window,
};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DemoListQuery {
    search: Option<String>,
    source: Option<String>,
    match_source: Option<String>,
    tag_id: Option<String>,
    map_name: Option<String>,
    status: Option<String>,
    sort: Option<String>,
    page: Option<u32>,
    page_size: Option<u32>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct DemoSummaryDto {
    id: Uuid,
    file_name: String,
    pub(super) path: String,
    display_name: String,
    map_name: Option<String>,
    match_date: Option<DateTime<Utc>>,
    duration_seconds: Option<f64>,
    total_rounds: Option<u32>,
    team_a_name: Option<String>,
    team_b_name: Option<String>,
    team_a_score: Option<u32>,
    team_b_score: Option<u32>,
    status: DemoStatus,
    players: Vec<String>,
    source: String,
    remark: String,
    content_sha256: Option<String>,
    file_size: u64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<DemoRecord> for DemoSummaryDto {
    fn from(demo: DemoRecord) -> Self {
        Self {
            id: demo.id,
            file_name: demo.file_name,
            path: catalog_path(&demo.path).to_string_lossy().into_owned(),
            display_name: demo.display_name,
            map_name: demo.map_name,
            match_date: demo.match_date,
            duration_seconds: demo.duration_seconds,
            total_rounds: demo.total_rounds,
            team_a_name: demo.team_a_name,
            team_b_name: demo.team_b_name,
            team_a_score: demo.team_a_score,
            team_b_score: demo.team_b_score,
            status: demo.status,
            players: demo.player_names,
            source: demo.source,
            remark: demo.remark,
            content_sha256: demo.content_sha256,
            file_size: demo.file_size,
            created_at: demo.created_at,
            updated_at: demo.updated_at,
        }
    }
}

pub(super) async fn list_demos(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<DemoListQuery>,
) -> ApiResult<Json<Page<DemoSummaryDto>>> {
    validate_demo_window(query.page, query.page_size)?;
    let status = query.status.as_deref().map(parse_status).transpose()?;
    let match_source = query
        .match_source
        .as_deref()
        .map(parse_match_source)
        .transpose()?;
    let tag_id = query.tag_id.as_deref().map(parse_id).transpose()?;
    let sort = parse_demo_sort(query.sort.as_deref())?;
    let page = state
        .storage
        .list_demos(DemoQuery {
            search: query.search,
            source: query.source,
            match_source,
            tag_id,
            map_name: query.map_name,
            status,
            sort,
            page: query.page,
            page_size: query.page_size,
        })
        .await?;
    Ok(Json(Page {
        items: page.items.into_iter().map(Into::into).collect(),
        total: page.total,
        page: page.page,
        page_size: page.page_size,
    }))
}

/// The distinct map names of the whole catalogue, for the library's map filter.
pub(super) async fn list_demo_map_names(
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<String>>> {
    Ok(Json(state.storage.list_demo_map_names().await?))
}

pub(super) async fn get_demo(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<DemoSummaryDto>> {
    let id = parse_id(&id)?;
    state
        .storage
        .get_demo(id)
        .await?
        .map(|demo| Json(demo.into()))
        .ok_or_else(|| ApiError::not_found("demo"))
}

pub(super) async fn patch_demo(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(patch): ApiJson<DemoPatch>,
) -> ApiResult<Json<DemoSummaryDto>> {
    let id = parse_id(&id)?;
    let demo = state
        .storage
        .patch_demo(id, patch)
        .await?
        .ok_or_else(|| ApiError::not_found("demo"))?;
    state.events.publish("demo", "updated", Some(id));
    Ok(Json(demo.into()))
}

pub(super) async fn get_demo_metadata(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<DemoMetadata>> {
    let id = parse_id(&id)?;
    state
        .storage
        .get_demo_metadata(id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("demo"))
}

pub(super) async fn update_demo_metadata(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(update): ApiJson<DemoMetadataUpdate>,
) -> ApiResult<Json<DemoMetadata>> {
    let id = parse_id(&id)?;
    let metadata = state
        .storage
        .update_demo_metadata(id, update)
        .await?
        .ok_or_else(|| ApiError::not_found("demo"))?;
    state.events.publish("demo", "metadata_updated", Some(id));
    Ok(Json(metadata))
}

pub(super) async fn update_demo_metadata_batch(
    State(state): State<AppState>,
    ApiJson(update): ApiJson<DemoMetadataBatchUpdate>,
) -> ApiResult<Json<Vec<DemoMetadata>>> {
    let metadata = state.storage.update_demo_metadata_batch(update).await?;
    for item in &metadata {
        state
            .events
            .publish("demo", "metadata_updated", Some(item.demo_id));
    }
    Ok(Json(metadata))
}

pub(super) async fn list_review_tags(
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<ReviewTag>>> {
    Ok(Json(state.storage.list_review_tags().await?))
}

pub(super) async fn create_review_tag(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<ReviewTagCreate>,
) -> ApiResult<(StatusCode, Json<ReviewTag>)> {
    let tag = state.storage.create_review_tag(input).await?;
    state.events.publish("review_tag", "created", Some(tag.id));
    Ok((StatusCode::CREATED, Json(tag)))
}

pub(super) async fn update_review_tag(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(input): ApiJson<ReviewTagCreate>,
) -> ApiResult<Json<ReviewTag>> {
    let id = parse_id(&id)?;
    let tag = state
        .storage
        .update_review_tag(id, input)
        .await?
        .ok_or_else(|| ApiError::not_found("review tag"))?;
    state.events.publish("review_tag", "updated", Some(id));
    Ok(Json(tag))
}

pub(super) async fn delete_review_tag(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<StatusCode> {
    let id = parse_id(&id)?;
    if !state.storage.delete_review_tag(id).await? {
        return Err(ApiError::not_found("review tag"));
    }
    state.events.publish("review_tag", "deleted", Some(id));
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn get_round_review_metadata(
    State(state): State<AppState>,
    AxumPath((id, round)): AxumPath<(String, u32)>,
) -> ApiResult<Json<RoundReviewMetadata>> {
    let id = parse_id(&id)?;
    state
        .storage
        .get_round_review_metadata(id, round)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("round"))
}

pub(super) async fn update_round_review_metadata(
    State(state): State<AppState>,
    AxumPath((id, round)): AxumPath<(String, u32)>,
    ApiJson(update): ApiJson<ReviewMetadataUpdate>,
) -> ApiResult<Json<RoundReviewMetadata>> {
    let id = parse_id(&id)?;
    let metadata = state
        .storage
        .update_round_review_metadata(id, round, update)
        .await?
        .ok_or_else(|| ApiError::not_found("round"))?;
    state
        .events
        .publish("round", "review_metadata_updated", Some(id));
    Ok(Json(metadata))
}

pub(super) async fn delete_demo(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<StatusCode> {
    let id = parse_id(&id)?;
    if !state.storage.delete_demo(id).await? {
        return Err(ApiError::not_found("demo"));
    }
    state.events.publish("demo", "deleted", Some(id));
    Ok(StatusCode::NO_CONTENT)
}
