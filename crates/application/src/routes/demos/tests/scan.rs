use std::path::{Path, PathBuf};

use axum::Json;
use vibe_cs_demo::{ParseCancellation, ValidationLimits, validate_demo};
use vibe_cs_domain::{DemoQuery, DemoStatus, MatchAnalysis};

use crate::AppState;

use super::super::import::{PreparedImportBatch, PreparedImportDemo, publish_prepared_batch};
use super::super::scan::{import_candidates, reconcile_missing_demos, record_from_validated};
use super::persist_completed_analysis;

#[tokio::test]
async fn import_validates_magic_hashes_content_and_skips_duplicate_bytes() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let first = directory.path().join("first.dem");
    let second = directory.path().join("second.dem");
    std::fs::write(&first, b"PBDEMS2\0fixture!").expect("first demo");
    std::fs::write(&second, b"PBDEMS2\0fixture!").expect("second demo");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().join("data"));

    let first_result =
        import_candidates(&state, vec![first.to_string_lossy().into_owned()], "local")
            .await
            .expect("first import");
    let duplicate_result =
        import_candidates(&state, vec![second.to_string_lossy().into_owned()], "local")
            .await
            .expect("duplicate import");

    assert_eq!(first_result.imported, 1);
    assert_eq!(duplicate_result.skipped, 1);
    let page = storage
        .list_demos(DemoQuery::default())
        .await
        .expect("demos");
    assert_eq!(page.total, 1);
    assert_eq!(
        page.items[0].content_sha256.as_deref().map(str::len),
        Some(64)
    );
}

#[tokio::test]
async fn prepared_import_recovers_missing_and_tampered_content_owners() {
    for stale_kind in ["missing", "tampered"] {
        let directory = tempfile::tempdir().expect("temporary directory");
        let stale_path = directory.path().join(format!("{stale_kind}-owner.dem"));
        let seed_path = directory.path().join("seed.dem");
        std::fs::write(&seed_path, b"PBDEMS2\0fixture!").expect("seed Demo");
        let validated = validate_demo(
            &seed_path,
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .expect("validated Demo");
        let mut owner = record_from_validated(validated.clone(), "local").expect("owner record");
        owner.path = stale_path.to_string_lossy().into_owned();
        owner.file_name = stale_path
            .file_name()
            .expect("file name")
            .to_string_lossy()
            .into_owned();
        if stale_kind == "missing" {
            owner.status = DemoStatus::Missing;
        } else {
            owner.status = DemoStatus::Ready;
            std::fs::write(&stale_path, b"PBDEMS2\0tampered").expect("same-size tampered owner");
        }
        let storage = vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage");
        storage.put_demo(owner.clone()).await.expect("owner Demo");
        let state = AppState::new(storage.clone(), directory.path().join("data"));
        let staging_dir = directory.path().join(format!("{stale_kind}.staging"));
        let relative_path = PathBuf::from("file-0/incoming.dem");
        let staged_path = staging_dir.join(&relative_path);
        std::fs::create_dir_all(staged_path.parent().expect("staged parent"))
            .expect("staged directory");
        std::fs::write(&staged_path, b"PBDEMS2\0fixture!").expect("incoming Demo");
        let incoming = validate_demo(
            &staged_path,
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .expect("validated incoming Demo");
        let final_dir = directory.path().join(format!("{stale_kind}.published"));

        let Json(result) = publish_prepared_batch(
            &state,
            PreparedImportBatch {
                demos: vec![PreparedImportDemo {
                    relative_path,
                    size: incoming.size,
                    sha256: incoming.sha256.clone(),
                }],
                discovered: 1,
                skipped: 0,
            },
            &staging_dir,
            &final_dir,
        )
        .await
        .expect("publish upload");

        assert_eq!(result.imported, 0);
        assert_eq!(result.updated, 1);
        assert_eq!(result.skipped, 0);
        let recovered = storage
            .get_demo(owner.id)
            .await
            .expect("Demo lookup")
            .expect("recovered Demo");
        assert_eq!(recovered.id, owner.id);
        assert_eq!(
            std::fs::canonicalize(
                Path::new(&recovered.path)
                    .parent()
                    .and_then(Path::parent)
                    .expect("published batch parent"),
            )
            .expect("published batch canonical path"),
            std::fs::canonicalize(&final_dir).expect("expected batch canonical path")
        );
        assert_eq!(
            validate_demo(
                Path::new(&recovered.path),
                ValidationLimits::default(),
                &ParseCancellation::default(),
            )
            .expect("recovered validation")
            .sha256,
            incoming.sha256
        );
    }
}

#[tokio::test]
async fn changed_demo_content_invalidates_persisted_analysis() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("changed.dem");
    std::fs::write(&path, b"PBDEMS2\0version1").expect("first version");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().join("data"));
    import_candidates(&state, vec![path.to_string_lossy().into_owned()], "local")
        .await
        .expect("initial import");
    let record = storage
        .list_demos(DemoQuery::default())
        .await
        .expect("demos")
        .items
        .remove(0);
    persist_completed_analysis(
        &storage,
        MatchAnalysis {
            demo_id: record.id,
            map_name: "de_safe".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 1.0,
            verified_total_ticks: None,
            timeline_events: std::collections::BTreeMap::new(),
            teams: vec![],
            players: vec![],
            rounds: vec![],
            highlights: vec![],
        },
    )
    .await;
    std::fs::write(&path, b"PBDEMS2\0version2").expect("second version");

    import_candidates(&state, vec![path.to_string_lossy().into_owned()], "local")
        .await
        .expect("changed import");

    assert_eq!(
        storage
            .get_demo(record.id)
            .await
            .expect("demo")
            .expect("record")
            .status,
        DemoStatus::Discovered
    );
    assert!(
        storage
            .get_analysis(record.id)
            .await
            .expect("analysis")
            .is_none()
    );
}

#[tokio::test]
async fn watched_file_disappearance_and_return_have_explicit_states() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("watched.dem");
    std::fs::write(&path, b"PBDEMS2\0watched!").expect("watched demo");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().join("data"));

    import_candidates(&state, vec![path.to_string_lossy().into_owned()], "watch")
        .await
        .expect("initial import");
    let mut record = storage
        .list_demos(DemoQuery::default())
        .await
        .expect("demos")
        .items
        .remove(0);
    record.status = DemoStatus::Ready;
    record.player_names = vec!["FalleN".to_owned(), "m0NESY".to_owned()];
    storage
        .put_demo(record.clone())
        .await
        .expect("ready summary");

    std::fs::remove_file(&path).expect("remove watched demo");
    let changed =
        reconcile_missing_demos(&state, &[directory.path().to_string_lossy().into_owned()])
            .await
            .expect("reconciliation");
    assert_eq!(changed, 1);
    assert_eq!(
        storage
            .get_demo(record.id)
            .await
            .expect("demo")
            .expect("record")
            .status,
        DemoStatus::Missing
    );

    std::fs::write(&path, b"PBDEMS2\0watched!").expect("restore watched demo");
    import_candidates(&state, vec![path.to_string_lossy().into_owned()], "watch")
        .await
        .expect("restored import");
    let restored = storage
        .get_demo(record.id)
        .await
        .expect("demo")
        .expect("record");
    assert_eq!(restored.status, DemoStatus::Discovered);
    assert_eq!(restored.player_names, vec!["FalleN", "m0NESY"]);
}
