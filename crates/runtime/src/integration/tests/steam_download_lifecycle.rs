use std::{path::PathBuf, sync::Arc, time::Duration};

use chrono::Utc;
use uuid::Uuid;
use vibe_cs_application::IntegrationPort;
use vibe_cs_domain::{
    AppConfig, MatchDemoStatus, MatchDownloadJob, MatchDownloadStatus, MatchHistoryQuery,
    MatchHistoryResult, SteamMatchRecord,
};
use vibe_cs_storage::Storage;

use super::{FakeSteamBackend, sharing_code, steam_config, test_port};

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
    let port = test_port(storage, PathBuf::from("unused"));

    let jobs = port
        .list_active_match_downloads()
        .await
        .expect("active jobs");

    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].match_record_id, own_record.id);
    assert_eq!(jobs[0].status, MatchDownloadStatus::Downloading);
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
    let port = test_port(storage.clone(), root.path().to_path_buf()).with_steam_backend(Arc::new(
        FakeSteamBackend {
            history: Vec::new(),
            block_download: true,
        },
    ));
    port.sync_match_history().await.expect("sync history");
    let history = port
        .list_match_history(MatchHistoryQuery {
            page: Some(1),
            page_size: Some(10),
            ..MatchHistoryQuery::default()
        })
        .await
        .expect("list history");
    let record_id = history.items[0].id.clone();
    let started = port
        .start_match_download(record_id)
        .await
        .expect("start download");
    let job_id = started.id;
    port.cancel_match_download(job_id)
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
