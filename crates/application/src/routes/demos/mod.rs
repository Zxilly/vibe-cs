use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    routing::{get, patch, post},
};
use uuid::Uuid;
use vibe_cs_domain::{
    DEMO_MAX_PAGE, DEMO_MAX_PAGE_SIZE, DemoMatchSource, DemoRecord, DemoSort, DemoStatus,
};

use crate::{ApiError, ApiResult, AppState, DemoWatchStatus};

mod catalog;
mod export;
mod import;
mod playback;
mod scan;

#[cfg(test)]
mod tests;

use self::catalog::{
    create_review_tag, delete_demo, delete_review_tag, get_demo, get_demo_metadata,
    get_round_review_metadata, list_demo_map_names, list_demos, list_review_tags, patch_demo,
    update_demo_metadata, update_demo_metadata_batch, update_review_tag,
    update_round_review_metadata,
};
use self::export::export_demos;
use self::import::import_paths;
use self::playback::{
    clear_replay_cache, get_analysis, get_heatmap, get_preview_thumbnail, get_replay_binary,
    get_replay_cache_status, get_timeline_events, play_demo, preflight_demo, stop_playback,
};
use self::scan::scan_demos;

const MAXIMUM_PLAYBACK_REQUEST_BYTES: usize = 1024;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/demos/compact", get(list_demos))
        .route("/api/demos/maps", get(list_demo_map_names))
        .route("/api/demos/import", post(import_paths))
        .route("/api/demos/scan", post(scan_demos))
        .route("/api/demos/watch/status", get(watch_status))
        .route("/api/demos/watch/rescan", post(watch_rescan))
        .route(
            "/api/demos/{id}",
            get(get_demo).patch(patch_demo).delete(delete_demo),
        )
        .route(
            "/api/demos/{id}/metadata",
            get(get_demo_metadata).put(update_demo_metadata),
        )
        .route(
            "/api/demos/{id}/rounds/{round}/metadata",
            get(get_round_review_metadata).put(update_round_review_metadata),
        )
        .route(
            "/api/demos/metadata/batch",
            post(update_demo_metadata_batch),
        )
        .route("/api/demos/export", get(export_demos))
        .route(
            "/api/review-tags",
            get(list_review_tags).post(create_review_tag),
        )
        .route(
            "/api/review-tags/{id}",
            patch(update_review_tag).delete(delete_review_tag),
        )
        .route("/api/demos/{id}/analysis", get(get_analysis))
        .route("/api/demos/{id}/timeline-events", get(get_timeline_events))
        .route(
            "/api/demos/{id}/preview-thumbnail",
            get(get_preview_thumbnail),
        )
        .route("/api/demos/{id}/replay.bin", get(get_replay_binary))
        .route(
            "/api/replay-cache",
            get(get_replay_cache_status).delete(clear_replay_cache),
        )
        .route("/api/demos/{id}/heatmap", get(get_heatmap))
        .route(
            "/api/demos/{id}/playback/preflight",
            post(preflight_demo).layer(DefaultBodyLimit::max(MAXIMUM_PLAYBACK_REQUEST_BYTES)),
        )
        .route(
            "/api/demos/{id}/play",
            post(play_demo).layer(DefaultBodyLimit::max(MAXIMUM_PLAYBACK_REQUEST_BYTES)),
        )
        .route(
            "/api/playback/stop",
            post(stop_playback).layer(DefaultBodyLimit::max(MAXIMUM_PLAYBACK_REQUEST_BYTES)),
        )
}

async fn watch_status(State(state): State<AppState>) -> Json<DemoWatchStatus> {
    Json(state.demo_watch.status().await)
}

async fn watch_rescan(State(state): State<AppState>) -> ApiResult<Json<DemoWatchStatus>> {
    Ok(Json(state.demo_watch.rescan().await?))
}

/// The form a path takes in the catalogue and on the wire: canonical, but
/// without Windows' `\\?\` verbatim prefix, which `canonicalize` adds and the
/// Inspector's 「位置」 row would otherwise print. Applied where a path is
/// catalogued and again where a record becomes a [`catalog::DemoSummaryDto`],
/// so the API never exposes the prefix whatever form a row was stored in.
/// `dunce` keeps the prefix only where dropping it would change what the path
/// names (over 260 characters, reserved names).
fn catalog_path(path: impl AsRef<Path>) -> PathBuf {
    dunce::simplified(path.as_ref()).to_path_buf()
}

async fn get_demo_record(state: &AppState, id: &str) -> ApiResult<DemoRecord> {
    state
        .storage
        .get_demo(parse_id(id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("demo"))
}

fn parse_id(id: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| ApiError::invalid("id must be a UUID"))
}

fn parse_status(status: &str) -> ApiResult<DemoStatus> {
    match status {
        "discovered" => Ok(DemoStatus::Discovered),
        "indexing" => Ok(DemoStatus::Indexing),
        "analyzing" => Ok(DemoStatus::Analyzing),
        "ready" => Ok(DemoStatus::Ready),
        "failed" => Ok(DemoStatus::Failed),
        "missing" => Ok(DemoStatus::Missing),
        _ => Err(ApiError::invalid("unknown demo status")),
    }
}

fn parse_match_source(value: &str) -> ApiResult<DemoMatchSource> {
    match value {
        "challengermode" => Ok(DemoMatchSource::Challengermode),
        "ebot" => Ok(DemoMatchSource::Ebot),
        "esl" => Ok(DemoMatchSource::Esl),
        "esplay" => Ok(DemoMatchSource::Esplay),
        "esportal" => Ok(DemoMatchSource::Esportal),
        "esportligaen" => Ok(DemoMatchSource::Esportligaen),
        "faceit" => Ok(DemoMatchSource::Faceit),
        "fastcup" => Ok(DemoMatchSource::Fastcup),
        "five_eplay" => Ok(DemoMatchSource::FiveEplay),
        "matchzy" => Ok(DemoMatchSource::Matchzy),
        "perfect_world" => Ok(DemoMatchSource::PerfectWorld),
        "pracc" => Ok(DemoMatchSource::Pracc),
        "renown" => Ok(DemoMatchSource::Renown),
        "valve" => Ok(DemoMatchSource::Valve),
        _ => Err(ApiError::invalid("unsupported demo match_source")),
    }
}

fn parse_demo_sort(sort: Option<&str>) -> ApiResult<Option<DemoSort>> {
    sort.map(|sort| match sort {
        "updated_desc" => Ok(DemoSort::UpdatedDesc),
        "updated_asc" => Ok(DemoSort::UpdatedAsc),
        "file_asc" => Ok(DemoSort::FileAsc),
        "file_desc" => Ok(DemoSort::FileDesc),
        "status_asc" => Ok(DemoSort::StatusAsc),
        "status_desc" => Ok(DemoSort::StatusDesc),
        "map_asc" => Ok(DemoSort::MapAsc),
        "map_desc" => Ok(DemoSort::MapDesc),
        "score_asc" => Ok(DemoSort::ScoreAsc),
        "score_desc" => Ok(DemoSort::ScoreDesc),
        "duration_asc" => Ok(DemoSort::DurationAsc),
        "duration_desc" => Ok(DemoSort::DurationDesc),
        "rounds_asc" => Ok(DemoSort::RoundsAsc),
        "rounds_desc" => Ok(DemoSort::RoundsDesc),
        _ => Err(ApiError::invalid("unknown demo sort")),
    })
    .transpose()
}

fn validate_demo_window(page: Option<u32>, page_size: Option<u32>) -> ApiResult<()> {
    if page.is_some_and(|page| !(1..=DEMO_MAX_PAGE).contains(&page)) {
        return Err(ApiError::invalid(format!(
            "demo page must be between 1 and {DEMO_MAX_PAGE}"
        )));
    }
    if page_size.is_some_and(|page_size| !(1..=DEMO_MAX_PAGE_SIZE).contains(&page_size)) {
        return Err(ApiError::invalid(format!(
            "demo page_size must be between 1 and {DEMO_MAX_PAGE_SIZE}"
        )));
    }
    Ok(())
}
