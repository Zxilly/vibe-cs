use std::{path::PathBuf, sync::Arc, time::Duration};

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_application::IntegrationPort;
use vibe_cs_domain::{
    AppConfig, MatchDemoStatus, MatchDownloadJob, MatchDownloadStatus, MatchHistoryResult,
    SteamMatchRecord,
};
use vibe_cs_storage::Storage;

use super::{FakeSteamBackend, PanickingSteamBackend, sharing_code, steam_config};
use crate::integration::RuntimeIntegrationPort;

#[tokio::test]
async fn match_history_restores_only_the_configured_accounts_active_downloads() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut config = AppConfig::default();
    config.steam.steam_id = "76561198000000000".to_owned();
    storage.put_config(config).await.expect("config");
    let now = Utc::now();
    let record = |steam_id: &str, token: u16| SteamMatchRecord {
        id: format!("{steam_id}:{token}"),
        steam_id: steam_id.to_owned(),
        match_id: token.to_string(),
        outcome_id: token.to_string(),
        token,
        map_name: None,
        played_at: None,
        score: None,
        result: MatchHistoryResult::Unknown,
        demo_status: MatchDemoStatus::Downloading,
        demo_id: None,
        last_error: None,
        synced_at: now,
        updated_at: now,
    };
    let own_record = record("76561198000000000", 1);
    let other_record = record("76561198000000001", 2);
    storage
        .put_steam_matches(vec![own_record.clone(), other_record.clone()])
        .await
        .expect("matches");
    for (record, status) in [
        (&own_record, MatchDownloadStatus::Downloading),
        (&other_record, MatchDownloadStatus::Downloading),
        (&own_record, MatchDownloadStatus::Completed),
    ] {
        storage
            .put_match_download_job(MatchDownloadJob {
                id: Uuid::new_v4(),
                match_record_id: record.id.clone(),
                status,
                downloaded_bytes: 10,
                total_bytes: Some(100),
                progress: 0.1,
                demo_id: None,
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            })
            .await
            .expect("job");
    }
    let port = RuntimeIntegrationPort::new(storage, PathBuf::from("unused"));

    let jobs = port
        .request("match_history_downloads_active", Value::Null)
        .await
        .expect("active jobs");

    assert_eq!(jobs.as_array().map(Vec::len), Some(1));
    assert_eq!(jobs[0]["match_record_id"], own_record.id);
    assert_eq!(jobs[0]["status"], "downloading");
}

#[tokio::test]
async fn fake_steam_download_can_be_cancelled_cooperatively() {
    let root = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let seed_code = sharing_code(31_000_000_000_000_001, 32_000_000_000_000_001, 201);
    storage
        .put_config(AppConfig {
            steam: steam_config(seed_code),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let port = RuntimeIntegrationPort::new(storage.clone(), root.path().to_path_buf())
        .with_steam_backend(Arc::new(FakeSteamBackend {
            history: Vec::new(),
            block_download: true,
        }));
    port.request("match_history_sync", Value::Null)
        .await
        .expect("sync history");
    let history = port
        .request("match_history", json!({ "page": 1, "page_size": 10 }))
        .await
        .expect("list history");
    let record_id = history["items"][0]["id"].as_str().expect("record id");
    let started = port
        .request("match_history_download", json!({ "match_id": record_id }))
        .await
        .expect("start download");
    let job_id = Uuid::parse_str(started["id"].as_str().expect("job id")).expect("UUID");
    port.request("match_history_download_cancel", json!({ "job_id": job_id }))
        .await
        .expect("cancel download");

    let cancelled = tokio::time::timeout(Duration::from_secs(2), async {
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
    .expect("download cancellation completes");
    assert_eq!(cancelled.status, MatchDownloadStatus::Cancelled);
    assert!(cancelled.demo_id.is_none());
}

#[tokio::test]
async fn terminal_persistence_failure_retries_until_the_download_is_durable() {
    let root = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let seed_code = sharing_code(33_000_000_000_000_001, 34_000_000_000_000_001, 203);
    storage
        .put_config(AppConfig {
            steam: steam_config(seed_code),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let port = RuntimeIntegrationPort::new(storage.clone(), root.path().to_path_buf())
        .with_steam_backend(Arc::new(FakeSteamBackend {
            history: Vec::new(),
            block_download: false,
        }))
        .with_steam_terminal_failures(1);
    port.request("match_history_sync", Value::Null)
        .await
        .expect("sync history");
    let history = port
        .request("match_history", json!({ "page": 1, "page_size": 10 }))
        .await
        .expect("list history");
    let record_id = history["items"][0]["id"]
        .as_str()
        .expect("record id")
        .to_owned();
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
                .expect("job");
            if job.status.is_terminal() && !port.steam_downloads.lock().await.contains_key(&job_id)
            {
                break job;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("terminal retry converges");
    assert_eq!(completed.status, MatchDownloadStatus::Completed);

    let duplicate = port
        .request("match_history_download", json!({ "match_id": record_id }))
        .await
        .expect("duplicate observes completed truth");
    assert_eq!(duplicate["status"], "completed");
}

#[tokio::test]
async fn panicking_download_backend_is_supervised_to_a_failed_terminal_record() {
    let root = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let seed_code = sharing_code(35_000_000_000_000_001, 36_000_000_000_000_001, 204);
    storage
        .put_config(AppConfig {
            steam: steam_config(seed_code),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let port = RuntimeIntegrationPort::new(storage.clone(), root.path().to_path_buf())
        .with_steam_backend(Arc::new(PanickingSteamBackend));
    port.request("match_history_sync", Value::Null)
        .await
        .expect("sync history");
    let history = port
        .request("match_history", json!({ "page": 1, "page_size": 10 }))
        .await
        .expect("list history");
    let record_id = history["items"][0]["id"]
        .as_str()
        .expect("record id")
        .to_owned();
    let started = port
        .request("match_history_download", json!({ "match_id": record_id }))
        .await
        .expect("start download");
    let job_id = Uuid::parse_str(started["id"].as_str().expect("job id")).expect("UUID");

    let failed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let job = storage
                .get_match_download_job(job_id)
                .await
                .expect("job")
                .expect("job");
            if job.status.is_terminal() && !port.steam_downloads.lock().await.contains_key(&job_id)
            {
                break job;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("panic supervisor terminalizes");
    assert_eq!(failed.status, MatchDownloadStatus::Failed);
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|error| error.contains("stopped unexpectedly"))
    );
    let record = storage
        .get_steam_match(record_id)
        .await
        .expect("Steam match")
        .expect("Steam match");
    assert_eq!(record.demo_status, MatchDemoStatus::Failed);
    let cancelled = port
        .request("match_history_download_cancel", json!({ "job_id": job_id }))
        .await
        .expect("terminal cancellation is idempotent");
    assert_eq!(cancelled["status"], "failed");
}
