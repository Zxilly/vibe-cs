use std::{io::SeekFrom, path::PathBuf, time::UNIX_EPOCH};

use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, Response, StatusCode, header},
};
use bytes::Bytes;
use futures_util::stream;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use vibe_cs_domain::MediaProxyStatus;

use crate::{ApiError, ApiQuery, ApiResult, AppState};

use super::{parse_id, response_build_error};

// The desktop custom protocol buffers one response before returning it to WebView.
// RFC 9110 15.3.7 permits a 206 to satisfy a requested range in smaller parts;
// Content-Range tells the media client which bytes to request next.
const MAXIMUM_MEDIA_RANGE_BYTES: u64 = 8 * 1024 * 1024;

pub(in crate::routes) async fn stream_media_file(
    path: &str,
    headers: HeaderMap,
    head_only: bool,
    missing_resource: &'static str,
) -> ApiResult<Response<Body>> {
    let mut file = tokio::fs::File::open(path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found(missing_resource)
        } else {
            error.into()
        }
    })?;
    let length = file.metadata().await?.len();
    let range = (!head_only)
        .then(|| headers.get(header::RANGE))
        .flatten()
        .map(|value| {
            value
                .to_str()
                .map_err(|_| ApiError::invalid("Range header is not ASCII"))
        })
        .transpose()?
        .map(|value| parse_byte_range(value, length))
        .transpose()?;
    let (start, end, status) = range.map_or(
        (0, length.saturating_sub(1), StatusCode::OK),
        |(start, end)| (start, end, StatusCode::PARTIAL_CONTENT),
    );
    if start > 0 {
        file.seek(SeekFrom::Start(start)).await?;
    }
    let remaining = if length == 0 { 0 } else { end - start + 1 };
    let stream = stream::try_unfold((file, remaining), |(mut file, remaining)| async move {
        if remaining == 0 {
            return Ok(None);
        }
        let capacity = usize::try_from(remaining.min(64 * 1024)).unwrap_or(64 * 1024);
        let mut buffer = vec![0_u8; capacity];
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            return Ok(None);
        }
        buffer.truncate(read);
        Ok::<_, std::io::Error>(Some((
            Bytes::from(buffer),
            (file, remaining.saturating_sub(read as u64)),
        )))
    });
    let mut builder = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, remaining)
        .header(
            header::CONTENT_TYPE,
            mime_guess::from_path(path).first_or_octet_stream().as_ref(),
        );
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{length}"),
        );
    }
    let body = if head_only {
        Body::empty()
    } else {
        Body::from_stream(stream)
    };
    builder.body(body).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_build_failed",
            error.to_string(),
        )
    })
}

fn parse_byte_range(value: &str, length: u64) -> ApiResult<(u64, u64)> {
    let value = value
        .strip_prefix("bytes=")
        .ok_or_else(|| ApiError::invalid("Range must use bytes"))?;
    if value.contains(',') || length == 0 {
        return Err(ApiError::new(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "invalid_range",
            "Requested byte range is not satisfiable",
        ));
    }
    let (start, end) = value
        .split_once('-')
        .ok_or_else(|| ApiError::invalid("Range must contain '-'"))?;
    let (start, end) = if start.is_empty() {
        let suffix = end
            .parse::<u64>()
            .map_err(|_| ApiError::invalid("Range suffix is invalid"))?;
        if suffix == 0 {
            return Err(ApiError::invalid("Range suffix must be positive"));
        }
        (
            length.saturating_sub(suffix.min(length).min(MAXIMUM_MEDIA_RANGE_BYTES)),
            length - 1,
        )
    } else {
        let start = start
            .parse::<u64>()
            .map_err(|_| ApiError::invalid("Range start is invalid"))?;
        let end = if end.is_empty() {
            length - 1
        } else {
            end.parse::<u64>()
                .map_err(|_| ApiError::invalid("Range end is invalid"))?
                .min(length - 1)
        };
        (start, end)
    };
    if start >= length || start > end {
        return Err(ApiError::new(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "invalid_range",
            "Requested byte range is not satisfiable",
        ));
    }
    Ok((
        start,
        end.min(start.saturating_add(MAXIMUM_MEDIA_RANGE_BYTES - 1)),
    ))
}

pub(super) async fn stream_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    let asset = state
        .storage
        .get_asset(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    stream_media_file(&asset.path, headers, false, "media asset file").await
}

pub(super) async fn head_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    let asset = state
        .storage
        .get_asset(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    stream_media_file(&asset.path, headers, true, "media asset file").await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ThumbnailQuery {
    #[serde(default)]
    pub(super) time: f64,
    #[serde(default = "default_thumbnail_width")]
    pub(super) width: u32,
    #[serde(default = "default_thumbnail_height")]
    pub(super) height: u32,
}

const fn default_thumbnail_width() -> u32 {
    320
}

const fn default_thumbnail_height() -> u32 {
    180
}

pub(super) fn validate_thumbnail_query(
    query: &ThumbnailQuery,
    duration_seconds: Option<f64>,
) -> ApiResult<()> {
    if !query.time.is_finite() || query.time < 0.0 {
        return Err(ApiError::invalid(
            "thumbnail time must be a finite non-negative number",
        ));
    }
    if duration_seconds.is_some_and(|duration| query.time > duration + 1.0 / 60.0) {
        return Err(ApiError::invalid("thumbnail time exceeds media duration"));
    }
    if !(32..=640).contains(&query.width) || !(18..=360).contains(&query.height) {
        return Err(ApiError::invalid(
            "thumbnail bounds must be within 32x18 and 640x360",
        ));
    }
    Ok(())
}

pub(super) async fn asset_thumbnail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<ThumbnailQuery>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    let asset = state
        .storage
        .get_asset(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    validate_thumbnail_query(&query, asset.duration_seconds)?;
    if !asset.kind.starts_with("video") && (asset.width.is_none() || asset.height.is_none()) {
        return Err(ApiError::invalid(
            "thumbnail generation requires a video asset",
        ));
    }
    let metadata = tokio::fs::metadata(&asset.path).await?;
    if !metadata.is_file() {
        return Err(ApiError::invalid("media asset path must be a regular file"));
    }
    let modified = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |value| value.as_nanos());
    let etag = format!(
        "\"{}-{}-{modified}-{:.6}-{}x{}\"",
        asset.id,
        metadata.len(),
        query.time,
        query.width,
        query.height,
    );
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, "private, no-cache")
            .body(Body::empty())
            .map_err(|error| response_build_error(&error));
    }
    let png = state
        .media
        .thumbnail(
            PathBuf::from(&asset.path),
            query.time,
            query.width,
            query.height,
        )
        .await?;
    if png.len() > 2 * 1024 * 1024 || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "invalid_adapter_response",
            "Thumbnail adapter did not return a bounded PNG",
        ));
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CONTENT_LENGTH, png.len())
        .header(header::CACHE_CONTROL, "private, no-cache")
        .header(header::ETAG, etag)
        .header("x-content-type-options", "nosniff")
        .body(Body::from(png))
        .map_err(|error| response_build_error(&error))
}

pub(super) async fn stream_asset_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    stream_asset_proxy_response(&state, &id, headers, false).await
}

pub(super) async fn head_asset_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    stream_asset_proxy_response(&state, &id, headers, true).await
}

async fn stream_asset_proxy_response(
    state: &AppState,
    id: &str,
    headers: HeaderMap,
    head_only: bool,
) -> ApiResult<Response<Body>> {
    let asset = state
        .storage
        .get_asset(parse_id(id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    if !matches!(&asset.proxy_status, MediaProxyStatus::Ready { .. }) {
        return Err(ApiError::not_found("media asset proxy"));
    }
    let path = asset
        .proxy_path
        .as_deref()
        .ok_or_else(|| ApiError::not_found("media asset proxy"))?;
    stream_media_file(path, headers, head_only, "media asset proxy").await
}
