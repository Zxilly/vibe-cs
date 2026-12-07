use super::*;

#[tokio::test]
async fn activity_feed_exposes_a_real_retry_for_failed_downloads() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    configure_steam_downloads(&storage, "76561198000000000").await;
    let job_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_steam_matches(vec![SteamMatchRecord {
            id: "76561198000000000:failed".to_owned(),
            steam_id: "76561198000000000".to_owned(),
            match_id: "failed".to_owned(),
            outcome_id: "failed-outcome".to_owned(),
            token: 42,
            map_name: Some("de_anubis".to_owned()),
            played_at: Some(now),
            score: Some("10:13".to_owned()),
            result: MatchHistoryResult::Loss,
            demo_status: MatchDemoStatus::Failed,
            demo_id: None,
            last_error: Some("download ticket expired".to_owned()),
            synced_at: now,
            updated_at: now,
        }])
        .await
        .expect("persist match record");
    storage
        .put_match_download_job(MatchDownloadJob {
            id: job_id,
            match_record_id: "76561198000000000:failed".to_owned(),
            status: MatchDownloadStatus::Failed,
            downloaded_bytes: 4_096,
            total_bytes: Some(8_192),
            progress: 0.5,
            demo_id: None,
            error: Some("download ticket expired".to_owned()),
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist failed download job");
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");

    assert_eq!(payload["items"][0]["id"], format!("download:{job_id}"));
    assert_eq!(payload["items"][0]["status"], "failed");
    assert_eq!(payload["items"][0]["error"], "download ticket expired");
    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["retry_download", "open_match_history"])
    );
}

#[tokio::test]
async fn activity_feed_hides_download_retry_without_current_steam_credentials() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let match_record_id = "76561198000000000:unconfigured";
    storage
        .put_steam_matches(vec![SteamMatchRecord {
            id: match_record_id.to_owned(),
            steam_id: "76561198000000000".to_owned(),
            match_id: "unconfigured".to_owned(),
            outcome_id: "unconfigured-outcome".to_owned(),
            token: 42,
            map_name: Some("de_anubis".to_owned()),
            played_at: Some(now),
            score: Some("10:13".to_owned()),
            result: MatchHistoryResult::Loss,
            demo_status: MatchDemoStatus::Failed,
            demo_id: None,
            last_error: Some("download ticket expired".to_owned()),
            synced_at: now,
            updated_at: now,
        }])
        .await
        .expect("persist match record");
    storage
        .put_match_download_job(MatchDownloadJob {
            id: Uuid::new_v4(),
            match_record_id: match_record_id.to_owned(),
            status: MatchDownloadStatus::Failed,
            downloaded_bytes: 4_096,
            total_bytes: Some(8_192),
            progress: 0.5,
            demo_id: None,
            error: Some("download ticket expired".to_owned()),
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist failed download job");
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?kind=download")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");

    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["open_match_history"])
    );
}

#[tokio::test]
async fn activity_feed_hides_download_retry_for_a_different_current_steam_account() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    configure_steam_downloads(&storage, "76561198000000001").await;
    let now = Utc::now();
    let match_record_id = "76561198000000000:previous-account";
    storage
        .put_steam_matches(vec![SteamMatchRecord {
            id: match_record_id.to_owned(),
            steam_id: "76561198000000000".to_owned(),
            match_id: "previous-account".to_owned(),
            outcome_id: "previous-account-outcome".to_owned(),
            token: 42,
            map_name: Some("de_anubis".to_owned()),
            played_at: Some(now),
            score: Some("10:13".to_owned()),
            result: MatchHistoryResult::Loss,
            demo_status: MatchDemoStatus::Failed,
            demo_id: None,
            last_error: Some("download ticket expired".to_owned()),
            synced_at: now,
            updated_at: now,
        }])
        .await
        .expect("persist match record");
    storage
        .put_match_download_job(MatchDownloadJob {
            id: Uuid::new_v4(),
            match_record_id: match_record_id.to_owned(),
            status: MatchDownloadStatus::Failed,
            downloaded_bytes: 4_096,
            total_bytes: Some(8_192),
            progress: 0.5,
            demo_id: None,
            error: Some("download ticket expired".to_owned()),
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist failed download job");
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?kind=download")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");

    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["open_match_history"])
    );
}

#[tokio::test]
async fn activity_feed_does_not_offer_retry_on_an_old_failure_while_a_newer_download_is_active() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    configure_steam_downloads(&storage, "76561198000000000").await;
    let failed_job_id = Uuid::new_v4();
    let active_job_id = Uuid::new_v4();
    let now = Utc::now();
    let match_record_id = "76561198000000000:retrying";
    storage
        .put_steam_matches(vec![SteamMatchRecord {
            id: match_record_id.to_owned(),
            steam_id: "76561198000000000".to_owned(),
            match_id: "retrying".to_owned(),
            outcome_id: "retrying-outcome".to_owned(),
            token: 44,
            map_name: Some("de_nuke".to_owned()),
            played_at: Some(now),
            score: Some("13:11".to_owned()),
            result: MatchHistoryResult::Win,
            demo_status: MatchDemoStatus::Downloading,
            demo_id: None,
            last_error: None,
            synced_at: now,
            updated_at: now,
        }])
        .await
        .expect("persist match record");
    for job in [
        MatchDownloadJob {
            id: failed_job_id,
            match_record_id: match_record_id.to_owned(),
            status: MatchDownloadStatus::Failed,
            downloaded_bytes: 1_024,
            total_bytes: Some(8_192),
            progress: 0.125,
            demo_id: None,
            error: Some("first ticket expired".to_owned()),
            error_code: None,
            created_at: now - chrono::Duration::seconds(2),
            updated_at: now - chrono::Duration::seconds(2),
        },
        MatchDownloadJob {
            id: active_job_id,
            match_record_id: match_record_id.to_owned(),
            status: MatchDownloadStatus::Downloading,
            downloaded_bytes: 2_048,
            total_bytes: Some(8_192),
            progress: 0.25,
            demo_id: None,
            error: None,
            error_code: None,
            created_at: now,
            updated_at: now,
        },
    ] {
        storage
            .put_match_download_job(job)
            .await
            .expect("persist download job");
    }
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?kind=download")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");

    assert_eq!(
        payload["items"][0]["id"],
        format!("download:{active_job_id}")
    );
    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["cancel", "open_match_history"])
    );
    assert_eq!(
        payload["items"][1]["id"],
        format!("download:{failed_job_id}")
    );
    assert_eq!(
        payload["items"][1]["available_actions"],
        serde_json::json!(["open_match_history"])
    );
}
