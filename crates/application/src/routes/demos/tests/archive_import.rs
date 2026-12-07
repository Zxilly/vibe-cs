use std::path::Path;

use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use vibe_cs_domain::DemoQuery;

use crate::{ApiJson, AppState};

use super::super::import::{ImportRequest, MAXIMUM_ARCHIVE_IMPORT_FILES, import_paths};
use super::demo_zip;

#[tokio::test]
async fn archive_file_count_failure_leaves_sources_and_database_untouched() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().to_path_buf());
    let paths = (0..=MAXIMUM_ARCHIVE_IMPORT_FILES)
        .map(|index| {
            directory
                .path()
                .join(format!("match-{index}.zip"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let error = import_paths(
        State(state),
        ApiJson(ImportRequest {
            paths,
            source: "local".to_owned(),
        }),
    )
    .await
    .expect_err("too many files must fail");
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
    assert!(!directory.path().join("uploads/demos").exists());
    assert_eq!(
        storage
            .list_demos(DemoQuery::default())
            .await
            .expect("demos")
            .total,
        0
    );
}

#[tokio::test]
async fn zip_import_validates_hashes_and_deduplicates_demo_entries() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().to_path_buf());
    let archive = demo_zip(&[
        ("one.dem", b"PBDEMS2\0same!!!!"),
        ("nested/two.dem", b"PBDEMS2\0same!!!!"),
        ("notes.txt", b"not extracted"),
    ]);
    let archive_path = directory.path().join("matches.zip");
    std::fs::write(&archive_path, &archive).expect("archive");
    let Json(result) = import_paths(
        State(state),
        ApiJson(ImportRequest {
            paths: vec![archive_path.to_string_lossy().into_owned()],
            source: "local".to_owned(),
        }),
    )
    .await
    .expect("import archive");
    assert_eq!(
        std::fs::read(&archive_path).expect("source archive"),
        archive
    );

    assert_eq!(result.discovered, 2);
    assert_eq!(result.imported, 1);
    assert_eq!(result.skipped, 1);
    let page = storage
        .list_demos(DemoQuery::default())
        .await
        .expect("demos");
    assert_eq!(page.total, 1);
    let stored = &page.items[0];
    assert_eq!(stored.content_sha256.as_deref().map(str::len), Some(64));
    assert!(Path::new(&stored.path).is_file());
    assert!(!directory.path().join("uploads/demos/notes.txt").exists());
}

#[tokio::test]
async fn invalid_zip_demo_rolls_back_files_and_database_batch() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().to_path_buf());
    let archive = demo_zip(&[
        ("valid.dem", b"PBDEMS2\0valid!!!"),
        ("invalid.dem", b"NOTADEMOinvalid!"),
    ]);
    let archive_path = directory.path().join("invalid.zip");
    std::fs::write(&archive_path, &archive).expect("archive");
    let error = import_paths(
        State(state),
        ApiJson(ImportRequest {
            paths: vec![archive_path.to_string_lossy().into_owned()],
            source: "local".to_owned(),
        }),
    )
    .await
    .expect_err("invalid archive must fail");
    assert_eq!(
        std::fs::read(&archive_path).expect("source archive"),
        archive
    );

    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        storage
            .list_demos(DemoQuery::default())
            .await
            .expect("demos")
            .total,
        0
    );
    let entries = std::fs::read_dir(directory.path().join("uploads/demos"))
        .expect("upload directory")
        .collect::<Result<Vec<_>, _>>()
        .expect("entries");
    assert_eq!(entries.len(), 0);
}

#[tokio::test]
async fn local_archive_rejects_traversal_without_touching_source_files() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let archive_path = directory.path().join("unsafe.zip");
    let archive = demo_zip(&[("../escape.dem", b"PBDEMS2\0fixture!")]);
    std::fs::write(&archive_path, &archive).expect("archive");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().join("data"));
    let error = import_paths(
        State(state),
        ApiJson(ImportRequest {
            paths: vec![archive_path.to_string_lossy().into_owned()],
            source: "local".to_owned(),
        }),
    )
    .await
    .expect_err("archive traversal must fail");
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        std::fs::read(&archive_path).expect("source archive"),
        archive
    );
    assert!(!directory.path().join("escape.dem").exists());
    assert_eq!(
        storage
            .list_demos(DemoQuery::default())
            .await
            .expect("demos")
            .total,
        0
    );
    let entries = std::fs::read_dir(directory.path().join("data/uploads/demos"))
        .expect("managed directory")
        .collect::<Result<Vec<_>, _>>()
        .expect("entries");
    assert_eq!(entries.len(), 0);
}

#[tokio::test]
async fn desktop_archive_bundle_copies_sources_and_imports_atomically() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let direct = directory.path().join("direct.dem");
    std::fs::write(&direct, b"PBDEMS2\0direct!!").expect("direct demo");
    let archive_path = directory.path().join("bundle.zip");
    std::fs::write(
        &archive_path,
        demo_zip(&[("archive.dem", b"PBDEMS2\0archive!")]),
    )
    .expect("archive");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().join("data"));

    let Json(result) = import_paths(
        State(state),
        ApiJson(ImportRequest {
            paths: vec![
                direct.to_string_lossy().into_owned(),
                archive_path.to_string_lossy().into_owned(),
            ],
            source: "local".to_owned(),
        }),
    )
    .await
    .expect("import local bundle");

    assert_eq!(result.imported, 2);
    assert!(
        direct.is_file(),
        "the selected source demo must be preserved"
    );
    assert!(
        archive_path.is_file(),
        "the selected archive must be preserved"
    );
    let page = storage
        .list_demos(DemoQuery::default())
        .await
        .expect("demos");
    assert_eq!(page.total, 2);
    assert!(page.items.iter().all(|demo| demo.source == "local"));
    assert!(
        page.items
            .iter()
            .all(|demo| Path::new(&demo.path).is_file())
    );
    assert!(page.items.iter().all(|demo| demo.path.contains("uploads")));
}
