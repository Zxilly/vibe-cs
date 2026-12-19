use super::*;

#[tokio::test]
async fn player_directory_rejects_missing_or_unknown_current_sort_contract() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    for path in [
        "/api/players?page=1&page_size=24",
        "/api/players?page=1&page_size=24&sort=rating&direction=desc",
        "/api/players?page=1&page_size=24&sort=kills&direction=sideways",
    ] {
        let response = dispatcher
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn demo_collection_returns_only_the_current_summary_shape() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    storage
        .put_demo(DemoRecord {
            id: Uuid::new_v4(),
            path: "C:/matches/major-m1.dem".to_owned(),
            file_name: "major-m1.dem".to_owned(),
            display_name: "Major M1".to_owned(),
            source: "local".to_owned(),
            status: DemoStatus::Ready,
            map_name: Some("de_mirage".to_owned()),
            match_date: Some(now),
            duration_seconds: Some(2_400.0),
            total_rounds: Some(24),
            team_a_name: Some("Spirit".to_owned()),
            team_b_name: Some("Vitality".to_owned()),
            team_a_score: Some(13),
            team_b_score: Some(11),
            player_names: vec!["donk".to_owned(), "ZywOo".to_owned()],
            remark: String::new(),
            content_sha256: Some("ab".repeat(32)),
            file_size: 42,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist demo");
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/demos/compact?page=1&page_size=20")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("response body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("demo page");
    let item = payload["items"][0].as_object().expect("demo summary");
    let mut keys = item.keys().map(String::as_str).collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "content_sha256",
            "created_at",
            "display_name",
            "duration_seconds",
            "file_name",
            "file_size",
            "id",
            "map_name",
            "match_date",
            "path",
            "players",
            "remark",
            "source",
            "status",
            "team_a_name",
            "team_a_score",
            "team_b_name",
            "team_b_score",
            "total_rounds",
            "updated_at",
        ]
    );
    assert_eq!(item["players"], serde_json::json!(["donk", "ZywOo"]));
}
