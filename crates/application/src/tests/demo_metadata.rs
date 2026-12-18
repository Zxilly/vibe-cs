use super::*;

#[tokio::test]
async fn demo_metadata_routes_persist_catalog_tags_comment_and_match_source() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let demo_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_demo(DemoRecord {
            id: demo_id,
            path: "C:/matches/metadata.dem".to_owned(),
            file_name: "metadata.dem".to_owned(),
            display_name: "Metadata".to_owned(),
            source: "local".to_owned(),
            status: DemoStatus::Discovered,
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
            content_sha256: Some("c".repeat(64)),
            file_size: 42,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist demo");
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let create = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/review-tags")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(r##"{"name":"Major","color":"#dc2626"}"##))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(create.status(), axum::http::StatusCode::CREATED);
    let tag: vibe_cs_domain::ReviewTag = serde_json::from_slice(
        &to_bytes(create.into_body(), 64 * 1024)
            .await
            .expect("tag body"),
    )
    .expect("tag payload");

    let update = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/demos/{demo_id}/metadata"))
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"match_source":"faceit","comment":"Review R12","tag_ids":["{}"]}}"#,
                    tag.id
                )))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(update.status(), axum::http::StatusCode::OK);

    let read = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/demos/{demo_id}/metadata"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let metadata: vibe_cs_domain::DemoMetadata = serde_json::from_slice(
        &to_bytes(read.into_body(), 64 * 1024)
            .await
            .expect("metadata body"),
    )
    .expect("metadata payload");
    assert_eq!(metadata.comment, "Review R12");
    assert_eq!(
        metadata.match_source,
        Some(vibe_cs_domain::DemoMatchSource::Faceit)
    );
    assert_eq!(metadata.tags, vec![tag]);

    let filtered = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/demos/compact?match_source=faceit&tag_id={}",
                    metadata.tags[0].id
                ))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(filtered.status(), axum::http::StatusCode::OK);
    let filtered: serde_json::Value = serde_json::from_slice(
        &to_bytes(filtered.into_body(), 64 * 1024)
            .await
            .expect("filtered body"),
    )
    .expect("filtered payload");
    assert_eq!(filtered["total"], 1);

    let batch = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/demos/metadata/batch")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"demo_ids":["{demo_id}"],"set_match_source":true,"match_source":"valve","add_tag_ids":[],"remove_tag_ids":["{}"]}}"#,
                    metadata.tags[0].id
                )))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(batch.status(), axum::http::StatusCode::OK);
    let batch: Vec<vibe_cs_domain::DemoMetadata> = serde_json::from_slice(
        &to_bytes(batch.into_body(), 64 * 1024)
            .await
            .expect("batch body"),
    )
    .expect("batch payload");
    assert_eq!(
        batch[0].match_source,
        Some(vibe_cs_domain::DemoMatchSource::Valve)
    );
    assert_eq!(batch[0].tags, [] as [vibe_cs_domain::ReviewTag; 0]);

    let json_export = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/demos/export?format=json&match_source=valve")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(json_export.status(), axum::http::StatusCode::OK);
    let json_export: serde_json::Value = serde_json::from_slice(
        &to_bytes(json_export.into_body(), 1024 * 1024)
            .await
            .expect("JSON export body"),
    )
    .expect("JSON export");
    assert_eq!(json_export["schema_version"], 1);
    assert_eq!(json_export["total"], 1);
    assert_eq!(json_export["demos"][0]["demo"]["id"], demo_id.to_string());

    let xlsx_export = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/demos/export?format=xlsx&match_source=valve")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(xlsx_export.status(), axum::http::StatusCode::OK);
    let xlsx_bytes = to_bytes(xlsx_export.into_body(), 8 * 1024 * 1024)
        .await
        .expect("XLSX export body");
    assert!(xlsx_bytes.starts_with(b"PK"));
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(xlsx_bytes)).expect("valid XLSX zip");
    assert!(archive.by_name("xl/workbook.xml").is_ok());
    assert!(archive.by_name("xl/worksheets/sheet2.xml").is_ok());
    if let Some(path) = std::env::var_os("VIBE_CS_XLSX_AUDIT_OUTPUT") {
        std::fs::write(path, archive.into_inner().into_inner()).expect("write XLSX audit fixture");
    }

    let rename = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/review-tags/{}", metadata.tags[0].id))
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(r##"{"name":"Major event","color":"#b91c1c"}"##))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(rename.status(), axum::http::StatusCode::OK);

    let delete = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/review-tags/{}", metadata.tags[0].id))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(delete.status(), axum::http::StatusCode::NO_CONTENT);

    let rejected = dispatcher
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/demos/{demo_id}/metadata"))
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"match_source":null,"comment":"","tag_ids":[],"unexpected":true}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(rejected.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn player_and_source_bound_round_review_metadata_share_public_tags() {
    const PLAYER_ID: &str = "76561197960690195";
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let demo_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_demo(DemoRecord {
            id: demo_id,
            path: "C:/matches/review-metadata.dem".to_owned(),
            file_name: "review-metadata.dem".to_owned(),
            display_name: "Review metadata".to_owned(),
            source: "local".to_owned(),
            status: DemoStatus::Discovered,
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
            content_sha256: Some("d".repeat(64)),
            file_size: 512,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("persist Demo");
    persist_completed_analysis(
        &storage,
        MatchAnalysis {
            demo_id,
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 90.0,
            verified_total_ticks: Some(5_760),
            timeline_events: std::collections::BTreeMap::new(),
            teams: Vec::new(),
            players: vec![PlayerStats {
                steam_id: PLAYER_ID.to_owned(),
                spectator_slot: Some(1),
                name: "FalleN".to_owned(),
                team: "A".to_owned(),
                kills: 9,
                deaths: 14,
                assists: 6,
                headshots: 6,
                damage: 1_638,
                adr: 78.0,
                kill_death_ratio: 9.0 / 14.0,
                score: 20,
            }],
            rounds: vec![RoundSummary {
                number: 13,
                start_tick: 100_000,
                end_tick: 110_004,
                winner: "A".to_owned(),
                reason: "elimination".to_owned(),
                team_a_score: 7,
                team_b_score: 6,
                events: Vec::new(),
            }],
            highlights: Vec::new(),
        },
    )
    .await;
    let dispatcher = build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let create = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/review-tags")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(r##"{"name":"Retake","color":"#2563eb"}"##))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(create.status(), axum::http::StatusCode::CREATED);
    let tag: vibe_cs_domain::ReviewTag = serde_json::from_slice(
        &to_bytes(create.into_body(), 64 * 1024)
            .await
            .expect("tag body"),
    )
    .expect("tag payload");
    let update = format!(
        r#"{{"comment":"Review utility timing","tag_ids":["{}"]}}"#,
        tag.id
    );

    for path in [
        format!("/api/players/{PLAYER_ID}/metadata"),
        format!("/api/demos/{demo_id}/rounds/13/metadata"),
    ] {
        let response = dispatcher
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(&path)
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(Body::from(update.clone()))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), axum::http::StatusCode::OK, "{path}");
    }

    let player = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/players/{PLAYER_ID}/metadata"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let player: vibe_cs_domain::PlayerReviewMetadata = serde_json::from_slice(
        &to_bytes(player.into_body(), 64 * 1024)
            .await
            .expect("player body"),
    )
    .expect("player metadata");
    assert_eq!(player.steam_id, PLAYER_ID);
    assert_eq!(player.tags, vec![tag.clone()]);

    let round = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/demos/{demo_id}/rounds/13/metadata"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let round: vibe_cs_domain::RoundReviewMetadata = serde_json::from_slice(
        &to_bytes(round.into_body(), 64 * 1024)
            .await
            .expect("round body"),
    )
    .expect("round metadata");
    assert_eq!(round.source_sha256, "d".repeat(64));
    assert_eq!(round.round, 13);
    assert_eq!(round.tags, vec![tag]);

    let retired = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/demo-tags")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(retired.status(), axum::http::StatusCode::NOT_FOUND);
}
