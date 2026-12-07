use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_application::IntegrationPort;
use vibe_cs_demo::{ParseCancellation, ValidationLimits, validate_demo};
use vibe_cs_domain::{AppConfig, DemoRecord, DemoStatus, DomainError, MatchDownloadStatus};
use vibe_cs_integrations::decode_match_sharing_code;
use vibe_cs_storage::{DemoCatalogIdentity, Storage};

use super::{FakeSteamBackend, cataloged_demo, same_path_for_test, sharing_code, steam_config};
use crate::integration::{
    RuntimeIntegrationPort,
    steam_import::{import_downloaded_demo, import_downloaded_demo_replacing},
};

#[tokio::test]
async fn match_history_is_explicitly_unavailable_without_credentials() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, PathBuf::from("unused"));
    let error = port
        .request("match_history", json!({ "steam_id": "1" }))
        .await
        .expect_err("credentials are unavailable");
    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
}

#[tokio::test]
async fn fake_steam_sync_download_and_import_complete_the_vertical_slice() {
    let root = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let seed_code = sharing_code(11_000_000_000_000_001, 22_000_000_000_000_001, 101);
    let next_code = sharing_code(11_000_000_000_000_002, 22_000_000_000_000_002, 102);
    storage
        .put_config(AppConfig {
            steam: steam_config(seed_code),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let backend = Arc::new(FakeSteamBackend {
        history: vec![decode_match_sharing_code(&next_code).expect("next code")],
        block_download: false,
    });
    let port = RuntimeIntegrationPort::new(storage.clone(), root.path().to_path_buf())
        .with_steam_backend(backend);

    let sync = port
        .request("match_history_sync", Value::Null)
        .await
        .expect("sync history");
    assert_eq!(sync["created"], 2);
    assert_eq!(
        storage
            .get_config()
            .await
            .expect("config")
            .expect("saved config")
            .steam
            .known_share_code,
        next_code
    );
    let history = port
        .request("match_history", json!({ "page": 1, "page_size": 10 }))
        .await
        .expect("list history");
    assert_eq!(history["total"], 2);
    let record_id = history["items"][0]["id"]
        .as_str()
        .expect("record id")
        .to_owned();
    let trusted_played_at = "2025-06-19T20:15:42Z"
        .parse::<DateTime<Utc>>()
        .expect("trusted match date");
    let mut record = storage
        .get_steam_match(&record_id)
        .await
        .expect("match lookup")
        .expect("synced match");
    record.played_at = Some(trusted_played_at);
    storage.put_steam_match(record).await.expect("dated match");

    let started = port
        .request("match_history_download", json!({ "match_id": record_id }))
        .await
        .expect("start download");
    let job_id = Uuid::parse_str(started["id"].as_str().expect("job id")).expect("UUID");
    let completed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let job = storage
                .get_match_download_job(job_id)
                .await
                .expect("job")
                .expect("persisted job");
            if job.status.is_terminal() {
                break job;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("download completes");
    assert_eq!(completed.status, MatchDownloadStatus::Completed);
    assert!((completed.progress - 1.0).abs() < f64::EPSILON);
    let demo_id = completed.demo_id.expect("imported demo id");
    let demo = storage
        .get_demo(demo_id)
        .await
        .expect("demo")
        .expect("imported demo");
    assert_eq!(demo.source, "download");
    assert_eq!(demo.match_date, Some(trusted_played_at));
    assert!(Path::new(&demo.path).is_file());
}

#[tokio::test]
async fn steam_import_adds_a_trusted_date_to_an_undated_duplicate_without_replacing_demo_truth() {
    let root = tempfile::tempdir().expect("temporary directory");
    let existing_path = root.path().join("cataloged.dem");
    let downloaded_path = root.path().join("downloaded.dem");
    std::fs::write(&existing_path, b"PBDEMS2\0fixture!").expect("cataloged demo");
    std::fs::write(&downloaded_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let validated = validate_demo(
        &existing_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated demo");
    let storage = Storage::open_in_memory().await.expect("storage");
    let trusted_played_at = "2025-06-19T20:15:42Z"
        .parse::<DateTime<Utc>>()
        .expect("trusted match date");
    let existing = DemoRecord {
        id: Uuid::new_v4(),
        path: validated.path.to_string_lossy().into_owned(),
        file_name: "cataloged.dem".to_owned(),
        display_name: "Cataloged truth".to_owned(),
        source: "local".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some("de_nuke".to_owned()),
        match_date: None,
        duration_seconds: Some(2_345.5),
        total_rounds: Some(24),
        team_a_name: Some("Alpha".to_owned()),
        team_b_name: Some("Bravo".to_owned()),
        team_a_score: Some(13),
        team_b_score: Some(11),
        player_names: vec!["Player One".to_owned()],
        remark: "analyzed locally".to_owned(),
        content_sha256: Some(validated.sha256),
        file_size: validated.size,
        created_at: trusted_played_at - chrono::Duration::days(10),
        updated_at: trusted_played_at - chrono::Duration::days(1),
    };
    storage
        .put_demo(existing.clone())
        .await
        .expect("cataloged demo");

    let imported = import_downloaded_demo(&storage, &downloaded_path, Some(trusted_played_at))
        .await
        .expect("duplicate import");

    let mut expected = existing;
    expected.match_date = Some(trusted_played_at);
    expected.updated_at = imported.updated_at;
    assert_eq!(imported, expected);
    assert_eq!(
        storage.get_demo(imported.id).await.expect("demo lookup"),
        Some(imported)
    );
}

#[tokio::test]
async fn steam_import_fails_closed_when_duplicate_match_dates_conflict() {
    let root = tempfile::tempdir().expect("temporary directory");
    let existing_path = root.path().join("cataloged.dem");
    let downloaded_path = root.path().join("downloaded.dem");
    std::fs::write(&existing_path, b"PBDEMS2\0fixture!").expect("cataloged demo");
    std::fs::write(&downloaded_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let storage = Storage::open_in_memory().await.expect("storage");
    let existing_played_at = "2025-06-19T20:15:42Z"
        .parse::<DateTime<Utc>>()
        .expect("existing match date");
    let conflicting_played_at = "2025-06-20T20:15:42Z"
        .parse::<DateTime<Utc>>()
        .expect("conflicting match date");
    let existing = import_downloaded_demo(&storage, &existing_path, Some(existing_played_at))
        .await
        .expect("initial import");

    let error = import_downloaded_demo(&storage, &downloaded_path, Some(conflicting_played_at))
        .await
        .expect_err("conflicting trusted dates must reject the duplicate import");

    assert!(matches!(error, DomainError::Conflict(ref message) if message.contains("match date")));
    assert_eq!(
        storage.get_demo(existing.id).await.expect("demo lookup"),
        Some(existing)
    );
}

#[tokio::test]
async fn steam_import_keeps_match_date_unknown_when_steam_has_no_played_at() {
    let root = tempfile::tempdir().expect("temporary directory");
    let downloaded_path = root.path().join("downloaded.dem");
    std::fs::write(&downloaded_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let storage = Storage::open_in_memory().await.expect("storage");

    let imported = import_downloaded_demo(&storage, &downloaded_path, None)
        .await
        .expect("undated import");

    assert_eq!(imported.match_date, None);
    assert_eq!(
        storage.get_demo(imported.id).await.expect("demo lookup"),
        Some(imported)
    );
}

#[tokio::test]
async fn steam_import_repairs_an_unusable_same_hash_catalog_entry_without_deleting_the_only_copy() {
    let root = tempfile::tempdir().expect("temporary directory");
    let stale_path = root.path().join("stale.dem");
    let downloaded_path = root.path().join("downloaded.dem");
    std::fs::write(&downloaded_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let validated = validate_demo(
        &downloaded_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated demo");
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut stale = cataloged_demo(&stale_path.to_string_lossy(), None);
    stale.status = DemoStatus::Missing;
    stale.content_sha256 = Some(validated.sha256.clone());
    stale.file_size = validated.size;
    storage.put_demo(stale.clone()).await.expect("stale Demo");
    let stale_identity = DemoCatalogIdentity {
        id: stale.id,
        path: stale.path.clone(),
        status: stale.status,
        content_sha256: stale.content_sha256.clone(),
        file_size: stale.file_size,
        updated_at: stale.updated_at,
    };

    let repaired =
        import_downloaded_demo_replacing(&storage, &downloaded_path, None, Some(stale_identity))
            .await
            .expect("repaired import");

    assert_eq!(repaired.id, stale.id);
    assert_eq!(repaired.status, DemoStatus::Discovered);
    assert!(Path::new(&repaired.path).is_file());
    assert_eq!(
        validate_demo(
            Path::new(&repaired.path),
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .expect("repaired Demo validation")
        .sha256,
        validated.sha256
    );
    assert!(same_path_for_test(
        Path::new(&repaired.path),
        &validated.path
    ));
}

#[tokio::test]
async fn steam_import_recovers_a_same_size_tampered_hash_owner_to_the_verified_copy() {
    let root = tempfile::tempdir().expect("temporary directory");
    let stale_path = root.path().join("stale.dem");
    let downloaded_path = root.path().join("downloaded.dem");
    std::fs::write(&stale_path, b"PBDEMS2\0fixture!").expect("cataloged demo");
    std::fs::write(&downloaded_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let validated = validate_demo(
        &stale_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated cataloged Demo");
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut stale = cataloged_demo(&validated.path.to_string_lossy(), None);
    stale.content_sha256 = Some(validated.sha256.clone());
    stale.file_size = validated.size;
    storage
        .put_demo(stale.clone())
        .await
        .expect("cataloged Demo");
    std::fs::write(&stale_path, b"PBDEMS2\0tampered").expect("same-size tampering");
    let expected_incoming =
        std::fs::canonicalize(&downloaded_path).expect("incoming canonical path before import");

    let repaired = import_downloaded_demo(&storage, &downloaded_path, None)
        .await
        .expect("recover from stale hash owner");

    assert_eq!(repaired.id, stale.id);
    assert_eq!(
        std::fs::canonicalize(&repaired.path).expect("repaired canonical path"),
        expected_incoming
    );
    assert_eq!(
        validate_demo(
            Path::new(&repaired.path),
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .expect("repaired Demo validation")
        .sha256,
        validated.sha256
    );
    assert_ne!(Path::new(&repaired.path), stale_path);
}

#[tokio::test]
async fn claimed_steam_import_preserves_a_linked_demo_replaced_during_download() {
    let root = tempfile::tempdir().expect("temporary directory");
    let linked_path = root.path().join("linked.dem");
    let incoming_path = root.path().join("incoming.dem");
    std::fs::write(&linked_path, b"PBDEMS2\0original").expect("original Demo");
    std::fs::write(&incoming_path, b"PBDEMS2\0download").expect("downloaded Demo");
    let linked_validation = validate_demo(
        &linked_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("linked validation");
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut linked = cataloged_demo(&linked_validation.path.to_string_lossy(), None);
    linked.content_sha256 = Some(linked_validation.sha256);
    linked.file_size = linked_validation.size;
    storage.put_demo(linked.clone()).await.expect("linked Demo");
    let claimed_identity = DemoCatalogIdentity {
        id: linked.id,
        path: linked.path.clone(),
        status: linked.status,
        content_sha256: linked.content_sha256.clone(),
        file_size: linked.file_size,
        updated_at: linked.updated_at,
    };
    std::fs::write(&linked_path, b"PBDEMS2\0newtruth").expect("new linked bytes");
    let replacement_validation = validate_demo(
        &linked_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("replacement validation");
    let mut replacement = linked.clone();
    replacement.content_sha256 = Some(replacement_validation.sha256.clone());
    replacement.file_size = replacement_validation.size;
    replacement.status = DemoStatus::Discovered;
    replacement.updated_at = Utc::now();
    storage
        .replace_demo_content(replacement.clone())
        .await
        .expect("concurrent replacement");

    let result =
        import_downloaded_demo_replacing(&storage, &incoming_path, None, Some(claimed_identity))
            .await;

    assert!(matches!(
        result,
        Err(DomainError::Conflict(ref message))
            if message.contains("after the download claim")
    ));
    assert_eq!(
        storage
            .get_demo(linked.id)
            .await
            .expect("Demo")
            .expect("Demo")
            .content_sha256,
        Some(replacement_validation.sha256)
    );
    assert!(incoming_path.is_file());
}
