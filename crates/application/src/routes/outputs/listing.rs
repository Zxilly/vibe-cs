use std::path::PathBuf;

use axum::{
    Json,
    extract::{Path, State},
};
use uuid::Uuid;

use crate::{ApiError, ApiQuery, ApiResult, AppState};

use super::{
    MAXIMUM_OUTPUT_SCAN_PER_KIND,
    filesystem::ManagedRoots,
    load_output, parse_id,
    types::{
        OutputAvailability, OutputItemDto, OutputKind, OutputListQuery, OutputMediaInfo,
        OutputPageDto, StoredOutput,
    },
};

/// Enough for several pages of a large library. Each entry is a handful of
/// small options, so the bound is about not growing without limit rather than
/// about memory pressure.
const MAXIMUM_MEDIA_CACHE_ENTRIES: usize = 512;

pub(super) async fn list_all_outputs(
    state: &AppState,
    roots: &ManagedRoots,
    kind: Option<OutputKind>,
    project_id: Option<Uuid>,
) -> ApiResult<(Vec<OutputItemDto>, bool)> {
    let fetch_limit = MAXIMUM_OUTPUT_SCAN_PER_KIND.saturating_add(1);
    let (clips, exports) = tokio::try_join!(
        async {
            if kind.is_none_or(|kind| kind == OutputKind::Recording) {
                state.storage.list_recorded_clips_limited(fetch_limit).await
            } else {
                Ok(Vec::new())
            }
        },
        async {
            if kind.is_none_or(|kind| kind == OutputKind::Export) {
                state
                    .storage
                    .list_export_jobs_limited(project_id, fetch_limit)
                    .await
            } else {
                Ok(Vec::new())
            }
        }
    )?;
    let scan_limited = clips.len() > MAXIMUM_OUTPUT_SCAN_PER_KIND as usize
        || exports.len() > MAXIMUM_OUTPUT_SCAN_PER_KIND as usize;
    let mut items = Vec::with_capacity(clips.len() + exports.len());
    for clip in clips
        .into_iter()
        .take(MAXIMUM_OUTPUT_SCAN_PER_KIND as usize)
    {
        items.push(StoredOutput::Recording(clip).into_dto(roots).await);
    }
    for export in exports
        .into_iter()
        .filter(|record| record.kind == "project")
        .take(MAXIMUM_OUTPUT_SCAN_PER_KIND as usize)
    {
        items.push(StoredOutput::Export(export).into_dto(roots).await);
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
    Ok((items, scan_limited))
}

pub(super) async fn list_outputs(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<OutputListQuery>,
) -> ApiResult<Json<OutputPageDto>> {
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(50).clamp(1, 200);
    let search = query
        .search
        .map(|search| search.trim().to_lowercase())
        .filter(|search| !search.is_empty());
    let roots = ManagedRoots::discover(state.data_dir()).await?;
    let (items, scan_limited) =
        list_all_outputs(&state, &roots, query.kind, query.project_id).await?;
    let filtered = items
        .into_iter()
        .filter(|item| {
            query
                .project_id
                .is_none_or(|project_id| item.project_id == Some(project_id))
        })
        .filter(|item| query.status.is_none_or(|status| item.status == status))
        .filter(|item| {
            query
                .availability
                .is_none_or(|availability| item.availability == availability)
        })
        .filter(|item| {
            search.as_ref().is_none_or(|search| {
                format!(
                    "{} {} {} {}",
                    item.title, item.file_name, item.media_kind, item.path
                )
                .to_lowercase()
                .contains(search)
            })
        })
        .collect::<Vec<_>>();
    let total = u64::try_from(filtered.len()).unwrap_or(u64::MAX);
    let skip = usize::try_from(u64::from(page - 1) * u64::from(page_size)).unwrap_or(usize::MAX);
    let mut items: Vec<OutputItemDto> = filtered
        .into_iter()
        .skip(skip)
        .take(page_size as usize)
        .collect();
    attach_media_info(&state, &mut items).await;
    Ok(Json(OutputPageDto {
        items,
        total,
        page,
        page_size,
        scan_limited,
    }))
}

/// The artboard's 「播放」 button on an output row.
///
/// It is a route of its own rather than a reuse of the recorded-clip stream
/// because an output is not always a recorded clip — an export has an
/// `ExportJob` id and a path, and no clip record to look it up by. Both kinds
/// resolve to a file here, and the same range-serving helper answers both, so
/// the two do not drift on seeking or on `Content-Type`.
///
/// A file that is missing or outside the managed roots is refused rather than
/// served: `availability` already told the page it could not be played, and a
/// stream route that reached past that check would be a way to read any path
/// the process can open.
pub(super) async fn resolve_output_path(
    state: &AppState,
    kind: &str,
    id: &str,
) -> ApiResult<String> {
    let kind = OutputKind::parse(kind)?;
    let id = parse_id(id)?;
    let roots = ManagedRoots::discover(state.data_dir()).await?;
    let item = load_output(state, kind, id).await?.into_dto(&roots).await;
    if item.availability != OutputAvailability::Present {
        return Err(ApiError::not_found("output file"));
    }
    Ok(item.path)
}

pub(super) async fn stream_output(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> ApiResult<axum::response::Response<axum::body::Body>> {
    let path = resolve_output_path(&state, &kind, &id).await?;
    crate::routes::media::stream_media_file(&path, headers, false, "output file").await
}

pub(super) async fn head_output(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> ApiResult<axum::response::Response<axum::body::Body>> {
    let path = resolve_output_path(&state, &kind, &id).await?;
    crate::routes::media::stream_media_file(&path, headers, true, "output file").await
}

/// Fills in [`OutputMediaInfo`] for the rows about to be rendered.
///
/// ── why this is here and not in `into_dto` ────────────────────────────────
///
/// `into_dto` runs for *every* output in the library, before filtering and
/// paging. Probing there would open one container per output per request — a
/// few hundred, on every keystroke in the search box — to render twenty rows.
/// Probing after the page is cut opens exactly as many as are shown.
///
/// ── the cache ─────────────────────────────────────────────────────────────
///
/// Keyed on path *and size*, so a file replaced in place is re-probed rather
/// than serving the previous file's resolution. It is bounded and dropped
/// wholesale when it grows past the bound: an LRU would be more precise and
/// this is a cache of a millisecond-scale operation, where the eviction policy
/// matters less than the bound existing at all.
///
/// A file that cannot be probed caches its failure, so a container `FFmpeg` does
/// not understand is not re-opened on every page turn.
async fn attach_media_info(state: &AppState, items: &mut [OutputItemDto]) {
    for item in items.iter_mut() {
        // A missing file has nothing to probe, and an unsafe path is one this
        // service has already decided not to touch.
        if item.availability != OutputAvailability::Present {
            continue;
        }
        let key = (item.path.clone(), item.size_bytes);
        if let Some(cached) = state.output_media_cache.lock().await.get(&key) {
            item.media.clone_from(cached);
            continue;
        }
        let probed = state
            .media
            .probe(PathBuf::from(&item.path))
            .await
            .ok()
            .map(|probe| OutputMediaInfo {
                width: probe.width,
                height: probe.height,
                duration_seconds: probe.duration_seconds,
                frame_rate: probe.frame_rate,
                video_codec: probe.video_codec,
                audio_codec: probe.audio_codec,
            });
        let mut cache = state.output_media_cache.lock().await;
        if cache.len() >= MAXIMUM_MEDIA_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, probed.clone());
        item.media = probed;
    }
}
