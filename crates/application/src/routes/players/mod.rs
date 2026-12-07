use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use vibe_cs_domain::{PlayerReviewMetadata, ReviewMetadataUpdate};

use crate::{
    ApiError, ApiJson, ApiQuery, ApiResult, AppState, AvatarCacheCleanup, AvatarCacheStatus,
    PlayerAvatar, PlayerComparison, PlayerComparisonQuery, PlayerDirectoryPage,
    PlayerDirectoryQuery, PlayerHeatmap, PlayerHeatmapQuery, PlayerMapPage, PlayerMapQuery,
    PlayerMatchPage, PlayerMatchQuery, PlayerProfile,
};

#[cfg(test)]
mod tests;

const AVATAR_CACHE_HEADER: HeaderName = HeaderName::from_static("x-vibe-cs-avatar-cache");

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/players", get(list_players))
        .route("/api/players/compare", get(compare_players))
        .route("/api/players/{steam_id}/heatmap", get(get_player_heatmap))
        .route("/api/players/{steam_id}/maps", get(list_player_maps))
        .route("/api/players/{steam_id}/matches", get(list_player_matches))
        .route(
            "/api/players/{steam_id}/metadata",
            get(get_player_review_metadata).put(update_player_review_metadata),
        )
        .route("/api/players/{steam_id}", get(get_player))
        .route(
            "/api/players/{steam_id}/avatar",
            get(get_avatar).head(head_avatar),
        )
        .route(
            "/api/avatar-cache",
            get(avatar_cache_status).delete(clear_avatar_cache),
        )
}

async fn get_player_review_metadata(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
) -> ApiResult<Json<PlayerReviewMetadata>> {
    state
        .storage()
        .get_player_review_metadata(steam_id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("player"))
}

async fn update_player_review_metadata(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
    ApiJson(update): ApiJson<ReviewMetadataUpdate>,
) -> ApiResult<Json<PlayerReviewMetadata>> {
    state
        .storage()
        .update_player_review_metadata(steam_id, update)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("player"))
}

async fn list_players(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<PlayerDirectoryQuery>,
) -> ApiResult<Json<PlayerDirectoryPage>> {
    state
        .players
        .list(query)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn compare_players(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<PlayerComparisonQuery>,
) -> ApiResult<Json<PlayerComparison>> {
    state
        .players
        .compare(query)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn get_player(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
) -> ApiResult<Json<PlayerProfile>> {
    state
        .players
        .get(steam_id)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn list_player_matches(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
    ApiQuery(query): ApiQuery<PlayerMatchQuery>,
) -> ApiResult<Json<PlayerMatchPage>> {
    query.validate()?;
    state
        .players
        .matches(steam_id, query)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn list_player_maps(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
    ApiQuery(query): ApiQuery<PlayerMapQuery>,
) -> ApiResult<Json<PlayerMapPage>> {
    query.validate()?;
    state
        .players
        .maps(steam_id, query)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn get_player_heatmap(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
    ApiQuery(query): ApiQuery<PlayerHeatmapQuery>,
) -> ApiResult<Json<PlayerHeatmap>> {
    query.validate()?;
    state
        .players
        .heatmap(steam_id, query)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn get_avatar(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
) -> ApiResult<Response> {
    let avatar = state.players.avatar(steam_id).await?;
    avatar_response(avatar, false)
}

async fn head_avatar(
    State(state): State<AppState>,
    Path(steam_id): Path<String>,
) -> ApiResult<Response> {
    let avatar = state.players.avatar(steam_id).await?;
    avatar_response(avatar, true)
}

fn avatar_response(avatar: PlayerAvatar, head_only: bool) -> ApiResult<Response> {
    if !matches!(
        avatar.content_type.as_str(),
        "image/jpeg" | "image/png" | "image/webp"
    ) {
        return Err(adapter_metadata_error("content type"));
    }

    let content_type = HeaderValue::from_str(&avatar.content_type)
        .map_err(|_| adapter_metadata_error("content type"))?;
    let content_length = HeaderValue::from_str(&avatar.bytes.len().to_string())
        .map_err(|_| adapter_metadata_error("content length"))?;
    let etag =
        HeaderValue::from_str(&avatar.etag).map_err(|_| adapter_metadata_error("entity tag"))?;
    let last_modified = avatar
        .last_modified
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    let last_modified = HeaderValue::from_str(&last_modified)
        .map_err(|_| adapter_metadata_error("modification time"))?;
    let cache_state = if avatar.cached { "hit" } else { "miss" };
    let body = if head_only {
        Body::empty()
    } else {
        Body::from(avatar.bytes)
    };
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(header::CONTENT_LENGTH, content_length);
    headers.insert(header::ETAG, etag);
    headers.insert(header::LAST_MODIFIED, last_modified);
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(AVATAR_CACHE_HEADER, HeaderValue::from_static(cache_state));
    Ok(response)
}

fn adapter_metadata_error(field: &str) -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "invalid_avatar_metadata",
        format!("Avatar adapter returned an invalid {field}"),
    )
}

async fn avatar_cache_status(State(state): State<AppState>) -> ApiResult<Json<AvatarCacheStatus>> {
    state
        .players
        .avatar_cache_status()
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn clear_avatar_cache(State(state): State<AppState>) -> ApiResult<Json<AvatarCacheCleanup>> {
    state
        .players
        .clear_avatar_cache()
        .await
        .map(Json)
        .map_err(Into::into)
}
