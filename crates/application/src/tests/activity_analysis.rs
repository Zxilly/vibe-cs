use super::*;

#[tokio::test]
async fn activity_feed_projects_the_exact_failed_analysis_attempt_and_error() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let demo_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_demo(DemoRecord {
            id: demo_id,
            path: "C:/matches/major-m1.dem".to_owned(),
            file_name: "major-m1.dem".to_owned(),
            display_name: "Major M1".to_owned(),
            source: "local".to_owned(),
            status: DemoStatus::Failed,
            map_name: Some("de_anubis".to_owned()),
            match_date: Some(now),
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
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist failed demo");
    let run_id = persist_failed_analysis(&storage, demo_id, "parser failed").await;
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

    assert_eq!(payload["items"][0]["id"], format!("analysis:{run_id}"));
    assert_eq!(payload["items"][0]["kind"], "analysis");
    assert_eq!(payload["items"][0]["job_id"], run_id.to_string());
    assert_eq!(payload["items"][0]["context_id"], demo_id.to_string());
    assert_eq!(payload["items"][0]["subject"], "Major M1");
    assert_eq!(payload["items"][0]["status"], "failed");
    assert!(payload["items"][0]["progress_percent"].is_null());
    assert_eq!(payload["items"][0]["error"], "parser failed");
    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["retry_analysis", "open_library"])
    );
}

#[tokio::test]
async fn activity_feed_counts_analysis_lifecycle_beyond_one_public_page() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let demos: Vec<DemoRecord> = (0..201)
        .map(|index| {
            let id = Uuid::new_v4();
            DemoRecord {
                id,
                path: format!("C:/matches/failed-{index}.dem"),
                file_name: format!("failed-{index}.dem"),
                display_name: format!("Failed {index}"),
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
                content_sha256: Some(id.simple().to_string().repeat(2)),
                file_size: 42,
                created_at: now,
                updated_at: now,
            }
        })
        .collect();
    let demo_ids = demos.iter().map(|demo| demo.id).collect::<Vec<_>>();
    storage
        .put_demos(demos)
        .await
        .expect("persist failed demos");
    for demo_id in demo_ids {
        persist_failed_analysis(&storage, demo_id, "parser failed").await;
    }
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?page=3&page_size=100")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let body = to_bytes(response.into_body(), 512 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("activity payload");

    assert_eq!(payload["total"], 201);
    assert_eq!(payload["page"], 3);
    assert_eq!(payload["page_size"], 100);
    assert_eq!(payload["items"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn activity_feed_includes_only_ready_demos_with_a_persisted_analysis_as_completed() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let demo_id = Uuid::new_v4();
    let unrelated_id = Uuid::new_v4();
    let now = Utc::now();
    let ready_demo = |id, name: &str| DemoRecord {
        id,
        path: format!("C:/matches/{id}.dem"),
        file_name: format!("{id}.dem"),
        display_name: name.to_owned(),
        source: "local".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some("de_anubis".to_owned()),
        match_date: Some(now),
        duration_seconds: None,
        total_rounds: None,
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: vec![],
        remark: String::new(),
        content_sha256: Some(id.simple().to_string().repeat(2)),
        file_size: 42,
        created_at: now,
        updated_at: now,
    };
    storage
        .put_demos(vec![
            ready_demo(demo_id, "Analyzed M1"),
            ready_demo(unrelated_id, "Ready only"),
        ])
        .await
        .expect("persist demos");
    let run_id = persist_completed_analysis(
        &storage,
        MatchAnalysis {
            demo_id,
            map_name: "de_anubis".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 120.0,
            verified_total_ticks: Some(7_680),
            timeline_events: std::collections::BTreeMap::new(),
            teams: vec![],
            players: vec![],
            rounds: vec![],
            highlights: vec![],
        },
    )
    .await;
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

    assert_eq!(payload["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(payload["items"][0]["id"], format!("analysis:{run_id}"));
    assert_eq!(payload["items"][0]["subject"], "Analyzed M1");
    assert_eq!(payload["items"][0]["status"], "completed");
    assert_eq!(payload["items"][0]["job_id"], run_id.to_string());
    assert!(payload["items"][0]["progress_percent"].is_null());
    assert_eq!(
        payload["items"][0]["available_actions"],
        serde_json::json!(["open_analysis", "open_library"])
    );
}
