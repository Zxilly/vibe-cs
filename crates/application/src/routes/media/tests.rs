use std::path::Path as FsPath;

use axum::{
    body::to_bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use chrono::DateTime;
use uuid::Uuid;
use vibe_cs_domain::{MediaAsset, MediaMetadataStatus, MediaProxyStatus};

use crate::{ApiJson, AppState, project_delivery::project_media_availability};

use super::{
    assets::{ImportAssetRequest, import_asset},
    streaming::{ThumbnailQuery, stream_media_file, validate_thumbnail_query},
};

#[tokio::test]
async fn range_chunks_preserve_requested_offsets_and_head_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large.mp4");
    let length = 1_248_924_755_u64;
    std::fs::File::create(&path)
        .unwrap()
        .set_len(length)
        .unwrap();
    let path = path.to_str().unwrap();
    let chunk = 8 * 1024 * 1024_u64;
    for (requested, start, end) in [
        ("bytes=0-".to_owned(), 0, chunk - 1),
        (format!("bytes={chunk}-"), chunk, 2 * chunk - 1),
        ("bytes=20-29".to_owned(), 20, 29),
        ("bytes=20-999999999".to_owned(), 20, 20 + chunk - 1),
        ("bytes=-4".to_owned(), length - 4, length - 1),
        (format!("bytes=-{}", chunk + 16), length - chunk, length - 1),
        (format!("bytes={}-", length - 4), length - 4, length - 1),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, requested.parse().unwrap());
        let response = stream_media_file(path, headers, false, "fixture")
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()[header::CONTENT_RANGE],
            format!("bytes {start}-{end}/{length}")
        );
        assert_eq!(
            response.headers()[header::CONTENT_LENGTH],
            (end - start + 1).to_string()
        );
        let body = to_bytes(response.into_body(), usize::try_from(chunk).unwrap())
            .await
            .unwrap();
        assert_eq!(u64::try_from(body.len()).unwrap(), end - start + 1);
    }
    let mut headers = HeaderMap::new();
    headers.insert(header::RANGE, "bytes=0-3".parse().unwrap());
    let head = stream_media_file(path, headers, true, "fixture")
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()[header::CONTENT_LENGTH], length.to_string());
    assert_eq!(to_bytes(head.into_body(), 0).await.unwrap().len(), 0);
    let full = stream_media_file(path, HeaderMap::new(), false, "fixture")
        .await
        .unwrap();
    assert_eq!(full.status(), StatusCode::OK);
    assert_eq!(full.headers()[header::CONTENT_LENGTH], length.to_string());
    assert!(!full.headers().contains_key(header::CONTENT_RANGE));
    let mut headers = HeaderMap::new();
    headers.insert(header::RANGE, format!("bytes={length}-").parse().unwrap());
    assert!(
        stream_media_file(path, headers, false, "fixture")
            .await
            .is_err()
    );
}

fn asset(path: &FsPath) -> MediaAsset {
    MediaAsset {
        id: Uuid::from_u128(1),
        project_id: None,
        path: path.to_string_lossy().into_owned(),
        name: "source.wav".to_owned(),
        kind: "audio".to_owned(),
        duration_seconds: Some(1.0),
        width: None,
        height: None,
        file_size: 4,
        has_audio: true,
        proxy_path: None,
        proxy_status: MediaProxyStatus::NotRequested,
        waveform: None,
        metadata_status: MediaMetadataStatus::Ready,
        markers: Vec::new(),
        created_at: DateTime::UNIX_EPOCH,
    }
}

#[tokio::test]
async fn availability_projection_preserves_present_metadata_truth() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("source.wav");
    std::fs::write(&path, b"RIFF").expect("fixture");

    assert_eq!(
        project_media_availability(asset(&path))
            .await
            .metadata_status,
        MediaMetadataStatus::Ready
    );
}

#[tokio::test]
async fn availability_projection_marks_a_missing_source_without_mutating_storage() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("missing.wav");
    let projected = project_media_availability(asset(&path)).await;

    assert!(matches!(
        projected.metadata_status,
        MediaMetadataStatus::Unavailable { ref message } if message.contains("missing")
    ));
}

#[tokio::test]
async fn failed_font_inspection_does_not_persist_an_unusable_font_asset() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("source.ttf");
    std::fs::write(&path, b"unusable font").expect("fixture");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    // The unavailable port exercises propagation of a failed inspection;
    // RuntimeMediaPort separately tests real and invalid SFNT files.
    let state = AppState::new(storage.clone(), directory.path().to_owned());
    let result = import_asset(
        State(state),
        ApiJson(ImportAssetRequest {
            project_id: None,
            path: path.to_string_lossy().into_owned(),
            name: None,
            kind: Some("font".to_owned()),
        }),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(
        storage.list_assets(None).await.expect("assets"),
        [] as [vibe_cs_domain::MediaAsset; 0]
    );
}

#[test]
fn thumbnail_query_is_bounded_by_media_and_preview_limits() {
    assert!(
        validate_thumbnail_query(
            &ThumbnailQuery {
                time: 1.0,
                width: 320,
                height: 180,
            },
            Some(2.0),
        )
        .is_ok()
    );
    assert!(
        validate_thumbnail_query(
            &ThumbnailQuery {
                time: 3.0,
                width: 320,
                height: 180,
            },
            Some(2.0),
        )
        .is_err()
    );
    assert!(
        validate_thumbnail_query(
            &ThumbnailQuery {
                time: 0.0,
                width: 1920,
                height: 1080,
            },
            Some(2.0),
        )
        .is_err()
    );
}
