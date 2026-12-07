use super::*;

#[tokio::test]
async fn activity_feed_exposes_recording_stage_ordinal_without_claiming_percentage() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let job_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_recording_job(RecordingJob {
            id: job_id,
            retry_of: None,
            status: JobStatus::Running,
            items: vec![],
            current_index: 0,
            progress: 0.425,
            message: "recording.stage.capturing".to_owned(),
            outputs: vec![],
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist recording job");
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

    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");
    assert_eq!(payload["items"][0]["id"], format!("recording:{job_id}"));
    assert_eq!(payload["items"][0]["kind"], "recording");
    assert_eq!(payload["items"][0]["job_id"], job_id.to_string());
    assert_eq!(payload["items"][0]["status"], "running");
    assert!(payload["items"][0]["progress_percent"].is_null());
    assert_eq!(payload["items"][0]["stage"], "recording.stage.capturing");
    assert_eq!(payload["items"][0]["completed_units"], 3);
    assert_eq!(payload["items"][0]["total_units"], 5);
    assert_eq!(payload["items"][0]["unit"], "stages");
    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["cancel", "open_outputs"])
    );
}

#[tokio::test]
async fn activity_feed_pages_the_globally_ordered_cross_workflow_projection() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let recording_id = Uuid::new_v4();
    let export_id = Uuid::new_v4();
    let demo_id = Uuid::new_v4();
    let now = Utc::now();
    let export_project_id = create_export_project(&storage).await;

    storage
        .put_recording_job(RecordingJob {
            id: recording_id,
            retry_of: None,
            status: JobStatus::Running,
            items: vec![],
            current_index: 0,
            progress: 0.0,
            message: "recording.stage.launching".to_owned(),
            outputs: vec![],
            error_code: None,
            created_at: now,
            updated_at: now + chrono::Duration::seconds(2),
        })
        .await
        .expect("persist recording job");
    storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: ExportJob {
                id: export_id,
                project_id: export_project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: "C:/exports/middle.mp4".to_owned(),
                error: None,
                error_code: None,
                created_at: now - chrono::Duration::seconds(1),
                updated_at: now + chrono::Duration::seconds(1),
            },
        })
        .await
        .expect("persist export job");
    storage
        .put_demo(DemoRecord {
            id: demo_id,
            path: "C:/matches/oldest.dem".to_owned(),
            file_name: "oldest.dem".to_owned(),
            display_name: "Oldest failed analysis".to_owned(),
            source: "local".to_owned(),
            status: DemoStatus::Failed,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: vec![],
            remark: String::new(),
            content_sha256: Some("ab".repeat(32)),
            file_size: 42,
            created_at: now - chrono::Duration::seconds(2),
            updated_at: now - chrono::Duration::seconds(2),
        })
        .await
        .expect("persist analysis lifecycle");
    let _analysis_run_id =
        persist_failed_analysis(&storage, demo_id, "analysis fixture failed").await;
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?page=2&page_size=1")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");

    assert_eq!(payload["total"], 3);
    assert_eq!(payload["page"], 2);
    assert_eq!(payload["page_size"], 1);
    assert_eq!(payload["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(payload["items"][0]["id"], format!("export:{export_id}"));
    assert_eq!(payload["summary"]["active"], 1);
    assert_eq!(payload["summary"]["failed"], 1);
    assert_eq!(payload["summary"]["completed"], 1);
}

#[tokio::test]
async fn activity_feed_filters_before_paging_without_changing_global_summary() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let recording_id = Uuid::new_v4();
    let demo_id = Uuid::new_v4();
    let now = Utc::now();

    storage
        .put_recording_job(RecordingJob {
            id: recording_id,
            retry_of: None,
            status: JobStatus::Running,
            items: vec![],
            current_index: 0,
            progress: 0.0,
            message: "recording.stage.launching".to_owned(),
            outputs: vec![],
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist recording job");
    storage
        .put_demo(DemoRecord {
            id: demo_id,
            path: "C:/matches/needle.dem".to_owned(),
            file_name: "needle.dem".to_owned(),
            display_name: "Needle failed analysis".to_owned(),
            source: "local".to_owned(),
            status: DemoStatus::Failed,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: vec![],
            remark: String::new(),
            content_sha256: Some("cd".repeat(32)),
            file_size: 42,
            created_at: now,
            updated_at: now - chrono::Duration::seconds(1),
        })
        .await
        .expect("persist analysis lifecycle");
    let analysis_run_id =
        persist_failed_analysis(&storage, demo_id, "analysis fixture failed").await;
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?kind=analysis&state=failed&search=needle&page=1&page_size=1")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");

    assert_eq!(payload["total"], 1);
    assert_eq!(payload["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        payload["items"][0]["id"],
        format!("analysis:{analysis_run_id}")
    );
    assert_eq!(payload["summary"]["total"], 2);
    assert_eq!(payload["summary"]["active"], 1);
    assert_eq!(payload["summary"]["failed"], 1);
}

#[tokio::test]
async fn activity_feed_rejects_an_unbounded_public_page() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?page=1&page_size=101")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn activity_feed_preserves_export_kind_error_and_terminal_actions() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let job_id = Uuid::new_v4();
    let project_id = create_export_project(&storage).await;
    let now = Utc::now();
    storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: ExportJob {
                id: job_id,
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: JobStatus::Failed,
                progress: 0.67,
                output_path: "C:/exports/major-m1.mp4".to_owned(),
                error: Some("encoder stopped".to_owned()),
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("persist export job");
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

    assert_eq!(payload["items"][0]["id"], format!("export:{job_id}"));
    assert_eq!(payload["items"][0]["kind"], "export");
    assert_eq!(payload["items"][0]["subtype"], "project");
    assert_eq!(payload["items"][0]["context_id"], project_id.to_string());
    assert_eq!(payload["items"][0]["status"], "failed");
    assert_eq!(payload["items"][0]["progress_percent"], 67);
    assert_eq!(payload["items"][0]["error"], "encoder stopped");
    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["open_outputs"])
    );
}

#[tokio::test]
async fn activity_feed_keeps_download_phase_and_hides_unprovable_percentage() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let job_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_steam_matches(vec![SteamMatchRecord {
            id: "76561198000000000:42".to_owned(),
            steam_id: "76561198000000000".to_owned(),
            match_id: "42".to_owned(),
            outcome_id: "420".to_owned(),
            token: 42,
            map_name: Some("de_anubis".to_owned()),
            played_at: Some(now),
            score: Some("13:10".to_owned()),
            result: MatchHistoryResult::Win,
            demo_status: MatchDemoStatus::Downloading,
            demo_id: None,
            last_error: None,
            synced_at: now,
            updated_at: now,
        }])
        .await
        .expect("persist match record");
    storage
        .put_match_download_job(MatchDownloadJob {
            id: job_id,
            match_record_id: "76561198000000000:42".to_owned(),
            status: MatchDownloadStatus::Decompressing,
            downloaded_bytes: 8_192,
            total_bytes: None,
            progress: 0.8,
            demo_id: None,
            error: None,
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist download job");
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
    assert_eq!(payload["items"][0]["kind"], "download");
    assert_eq!(payload["items"][0]["context_id"], "76561198000000000:42");
    assert_eq!(payload["items"][0]["status"], "decompressing");
    assert_eq!(payload["items"][0]["completed_units"], 8_192);
    assert_eq!(payload["items"][0]["unit"], "bytes");
    assert!(payload["items"][0]["total_units"].is_null());
    assert!(payload["items"][0]["progress_percent"].is_null());
    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["cancel", "open_match_history"])
    );
}
