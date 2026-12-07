use std::{path::PathBuf, sync::Arc};

use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;
use vibe_cs_application::IntegrationPort;
use vibe_cs_demo::{ParseCancellation, ValidationLimits, validate_demo};
use vibe_cs_domain::{
    AppConfig, DomainError, MatchDemoStatus, MatchHistoryResult, SteamMatchRecord,
};
use vibe_cs_storage::Storage;

use super::{FakeSteamBackend, cataloged_demo, sharing_code, steam_config};
use crate::integration::RuntimeIntegrationPort;

#[tokio::test]
async fn already_downloaded_match_backfills_its_trusted_date_before_returning_completed() {
    let root = tempfile::tempdir().expect("temporary directory");
    let demo_path = root.path().join("already-downloaded.dem");
    std::fs::write(&demo_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let validated = validate_demo(
        &demo_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated demo");
    let storage = Storage::open_in_memory().await.expect("storage");
    storage
        .put_config(AppConfig {
            steam: steam_config(sharing_code(1, 2, 3)),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let trusted_played_at = "2025-06-19T20:15:42Z"
        .parse::<DateTime<Utc>>()
        .expect("trusted match date");
    let mut demo = cataloged_demo(&validated.path.to_string_lossy(), None);
    demo.content_sha256 = Some(validated.sha256);
    demo.file_size = validated.size;
    storage.put_demo(demo.clone()).await.expect("demo");
    let now = Utc::now();
    let record = SteamMatchRecord {
        id: "76561198000000000:42".to_owned(),
        steam_id: "76561198000000000".to_owned(),
        match_id: "42".to_owned(),
        outcome_id: "420".to_owned(),
        token: 42,
        map_name: Some("de_nuke".to_owned()),
        played_at: Some(trusted_played_at),
        score: Some("13:11".to_owned()),
        result: MatchHistoryResult::Win,
        demo_status: MatchDemoStatus::Downloaded,
        demo_id: Some(demo.id),
        last_error: None,
        synced_at: now,
        updated_at: now,
    };
    storage
        .put_steam_match(record.clone())
        .await
        .expect("Steam match");
    let port = RuntimeIntegrationPort::new(storage.clone(), PathBuf::from("unused"));

    let completed = port
        .request("match_history_download", json!({ "match_id": record.id }))
        .await
        .expect("completed download");

    assert_eq!(completed["status"], "completed");
    assert_eq!(completed["demo_id"], demo.id.to_string());
    assert_eq!(
        storage
            .get_demo(demo.id)
            .await
            .expect("demo lookup")
            .expect("demo")
            .match_date,
        Some(trusted_played_at)
    );
    let stored_record = storage
        .get_steam_match(record.id)
        .await
        .expect("Steam match lookup")
        .expect("Steam match");
    assert_eq!(stored_record.demo_status, MatchDemoStatus::Downloaded);
    assert_eq!(stored_record.last_error, None);
}

#[tokio::test]
async fn already_downloaded_match_rejects_a_conflicting_trusted_date_without_a_job() {
    let root = tempfile::tempdir().expect("temporary directory");
    let demo_path = root.path().join("already-downloaded-conflict.dem");
    std::fs::write(&demo_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let validated = validate_demo(
        &demo_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated demo");
    let storage = Storage::open_in_memory().await.expect("storage");
    storage
        .put_config(AppConfig {
            steam: steam_config(sharing_code(1, 2, 3)),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let existing_played_at = "2025-06-19T20:15:42Z"
        .parse::<DateTime<Utc>>()
        .expect("existing match date");
    let conflicting_played_at = "2025-06-20T20:15:42Z"
        .parse::<DateTime<Utc>>()
        .expect("conflicting match date");
    let mut demo = cataloged_demo(&validated.path.to_string_lossy(), Some(existing_played_at));
    demo.content_sha256 = Some(validated.sha256);
    demo.file_size = validated.size;
    storage.put_demo(demo.clone()).await.expect("demo");
    let now = Utc::now();
    let record = SteamMatchRecord {
        id: "76561198000000000:43".to_owned(),
        steam_id: "76561198000000000".to_owned(),
        match_id: "43".to_owned(),
        outcome_id: "430".to_owned(),
        token: 43,
        map_name: Some("de_nuke".to_owned()),
        played_at: Some(conflicting_played_at),
        score: Some("13:11".to_owned()),
        result: MatchHistoryResult::Win,
        demo_status: MatchDemoStatus::Downloaded,
        demo_id: Some(demo.id),
        last_error: None,
        synced_at: now,
        updated_at: now,
    };
    storage
        .put_steam_match(record.clone())
        .await
        .expect("Steam match");
    let port = RuntimeIntegrationPort::new(storage.clone(), PathBuf::from("unused"));

    let error = port
        .request("match_history_download", json!({ "match_id": record.id }))
        .await
        .expect_err("conflicting trusted dates must reject the completed fast path");

    assert!(matches!(error, DomainError::Conflict(ref message) if message.contains("match date")));
    assert_eq!(
        storage.get_demo(demo.id).await.expect("demo lookup"),
        Some(demo)
    );
    assert_eq!(
        storage
            .list_match_download_jobs()
            .await
            .expect("download jobs"),
        [] as [vibe_cs_domain::MatchDownloadJob; 0]
    );
}

#[tokio::test]
async fn same_size_tampering_never_fast_completes_an_already_linked_demo() {
    let root = tempfile::tempdir().expect("temporary directory");
    let demo_path = root.path().join("tampered.dem");
    std::fs::write(&demo_path, b"PBDEMS2\0fixture!").expect("downloaded demo");
    let validated = validate_demo(
        &demo_path,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated demo");
    let storage = Storage::open_in_memory().await.expect("storage");
    storage
        .put_config(AppConfig {
            steam: steam_config(sharing_code(1, 2, 3)),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let mut demo = cataloged_demo(&validated.path.to_string_lossy(), None);
    demo.content_sha256 = Some(validated.sha256);
    demo.file_size = validated.size;
    storage.put_demo(demo.clone()).await.expect("demo");
    std::fs::write(&demo_path, b"PBDEMS2\0tampered").expect("same-size tampering");
    assert_eq!(
        std::fs::metadata(&demo_path).expect("metadata").len(),
        demo.file_size
    );
    let now = Utc::now();
    let record = SteamMatchRecord {
        id: "76561198000000000:44".to_owned(),
        steam_id: "76561198000000000".to_owned(),
        match_id: "44".to_owned(),
        outcome_id: "440".to_owned(),
        token: 44,
        map_name: None,
        played_at: None,
        score: None,
        result: MatchHistoryResult::Unknown,
        demo_status: MatchDemoStatus::Failed,
        demo_id: Some(demo.id),
        last_error: Some("previous failure".to_owned()),
        synced_at: now,
        updated_at: now,
    };
    storage
        .put_steam_match(record.clone())
        .await
        .expect("Steam match");
    let port = RuntimeIntegrationPort::new(storage.clone(), root.path().join("data"))
        .with_steam_backend(Arc::new(FakeSteamBackend {
            history: Vec::new(),
            block_download: true,
        }));

    let started = port
        .request("match_history_download", json!({ "match_id": record.id }))
        .await
        .expect("repair download starts");

    assert_eq!(started["status"], "queued");
    let job_id = Uuid::parse_str(started["id"].as_str().expect("job id")).expect("UUID");
    port.request("match_history_download_cancel", json!({ "job_id": job_id }))
        .await
        .expect("cancel repair download");
}

#[tokio::test]
async fn match_history_search_is_applied_before_runtime_pagination() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut config = AppConfig::default();
    config.steam.steam_id = "76561198000000000".to_owned();
    storage.put_config(config).await.expect("config");
    let now = Utc::now();
    let record = |token: u16, map_name: &str| SteamMatchRecord {
        id: format!("76561198000000000:{token}"),
        steam_id: "76561198000000000".to_owned(),
        match_id: token.to_string(),
        outcome_id: token.to_string(),
        token,
        map_name: Some(map_name.to_owned()),
        played_at: None,
        score: None,
        result: MatchHistoryResult::Unknown,
        demo_status: MatchDemoStatus::Available,
        demo_id: None,
        last_error: None,
        synced_at: now,
        updated_at: now,
    };
    storage
        .put_steam_matches(vec![record(1, "de_mirage"), record(2, "de_nuke")])
        .await
        .expect("matches");
    let port = RuntimeIntegrationPort::new(storage, PathBuf::from("unused"));

    let history = port
        .request(
            "match_history",
            json!({ "search": "NUKE", "page": 1, "page_size": 1 }),
        )
        .await
        .expect("filtered history");

    assert_eq!(history["total"], 1);
    assert_eq!(history["items"][0]["map_name"], "de_nuke");
}

#[tokio::test]
async fn match_download_rejects_missing_credentials_without_persisting_a_job() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let now = Utc::now();
    let record = SteamMatchRecord {
        id: "76561198000000000:42".to_owned(),
        steam_id: "76561198000000000".to_owned(),
        match_id: "42".to_owned(),
        outcome_id: "420".to_owned(),
        token: 42,
        map_name: Some("de_anubis".to_owned()),
        played_at: Some(now),
        score: Some("13:10".to_owned()),
        result: MatchHistoryResult::Win,
        demo_status: MatchDemoStatus::Available,
        demo_id: None,
        last_error: None,
        synced_at: now,
        updated_at: now,
    };
    storage
        .put_steam_matches(vec![record.clone()])
        .await
        .expect("match");
    let port = RuntimeIntegrationPort::new(storage.clone(), PathBuf::from("unused"));

    let error = port
        .request("match_history_download", json!({ "match_id": record.id }))
        .await
        .expect_err("missing Steam credentials must reject download");

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert_eq!(
        storage
            .list_match_download_jobs()
            .await
            .expect("download jobs"),
        [] as [vibe_cs_domain::MatchDownloadJob; 0]
    );
    assert_eq!(
        storage
            .get_steam_match(record.id.clone())
            .await
            .expect("match lookup"),
        Some(record)
    );
}

#[tokio::test]
async fn match_download_rejects_a_missing_web_api_key_without_persisting_or_mutating() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut config = AppConfig::default();
    config.steam.steam_id = "76561198000000000".to_owned();
    storage.put_config(config).await.expect("config");
    let now = Utc::now();
    let record = SteamMatchRecord {
        id: "76561198000000000:42".to_owned(),
        steam_id: "76561198000000000".to_owned(),
        match_id: "42".to_owned(),
        outcome_id: "420".to_owned(),
        token: 42,
        map_name: Some("de_anubis".to_owned()),
        played_at: Some(now),
        score: Some("13:10".to_owned()),
        result: MatchHistoryResult::Win,
        demo_status: MatchDemoStatus::Available,
        demo_id: None,
        last_error: None,
        synced_at: now,
        updated_at: now,
    };
    storage
        .put_steam_matches(vec![record.clone()])
        .await
        .expect("match");
    let port = RuntimeIntegrationPort::new(storage.clone(), PathBuf::from("unused"));

    let error = port
        .request("match_history_download", json!({ "match_id": record.id }))
        .await
        .expect_err("missing Web API key must reject download");

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert_eq!(
        storage
            .list_match_download_jobs()
            .await
            .expect("download jobs"),
        [] as [vibe_cs_domain::MatchDownloadJob; 0]
    );
    assert_eq!(
        storage
            .get_steam_match(record.id.clone())
            .await
            .expect("match lookup"),
        Some(record)
    );
}

#[tokio::test]
async fn match_download_rejects_a_previous_accounts_record_without_persisting_a_job() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut config = AppConfig::default();
    config.steam.steam_id = "76561198000000001".to_owned();
    config.steam.web_api_key = "a".repeat(32);
    storage.put_config(config).await.expect("config");
    let now = Utc::now();
    let record = SteamMatchRecord {
        id: "76561198000000000:42".to_owned(),
        steam_id: "76561198000000000".to_owned(),
        match_id: "42".to_owned(),
        outcome_id: "420".to_owned(),
        token: 42,
        map_name: Some("de_anubis".to_owned()),
        played_at: Some(now),
        score: Some("13:10".to_owned()),
        result: MatchHistoryResult::Win,
        demo_status: MatchDemoStatus::Available,
        demo_id: None,
        last_error: None,
        synced_at: now,
        updated_at: now,
    };
    storage
        .put_steam_matches(vec![record.clone()])
        .await
        .expect("match");
    let port = RuntimeIntegrationPort::new(storage.clone(), PathBuf::from("unused"));

    let error = port
        .request("match_history_download", json!({ "match_id": record.id }))
        .await
        .expect_err("previous account match must not be downloadable");

    assert!(matches!(error, DomainError::NotFound(_)));
    assert_eq!(
        storage
            .list_match_download_jobs()
            .await
            .expect("download jobs"),
        [] as [vibe_cs_domain::MatchDownloadJob; 0]
    );
    assert_eq!(
        storage
            .get_steam_match(record.id.clone())
            .await
            .expect("match lookup"),
        Some(record)
    );
}
