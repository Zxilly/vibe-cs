use axum::http::{Method, Uri};

use super::{
    DesktopBridge, DesktopCall, DesktopCommandError, DesktopMethod, MAXIMUM_BINARY_RESPONSE_BYTES,
    MAXIMUM_MEDIA_RESPONSE_BYTES,
    validation::{decode_hex, internal_uri, media_uri, validate_media_method},
};

#[tokio::test]
async fn large_export_range_survives_the_real_media_bridge() {
    use axum::http::{Request, StatusCode, header};
    use chrono::Utc;
    use std::{
        io::{Seek as _, SeekFrom, Write as _},
        sync::Arc,
    };
    use tokio::sync::OnceCell;
    use vibe_cs_domain::{ExportJob, JobStatus};
    use vibe_cs_storage::{ExportJobRecord, Storage};

    let directory = tempfile::tempdir().expect("transport fixture");
    let exports = directory.path().join("exports");
    std::fs::create_dir(&exports).unwrap();
    let path = exports.join("large.mp4");
    let length = u64::try_from(MAXIMUM_MEDIA_RESPONSE_BYTES).unwrap() + 1;
    let mut file = std::fs::File::create(&path).unwrap();
    file.set_len(length).unwrap();
    file.write_all(b"HEAD").unwrap();
    file.seek(SeekFrom::End(-4)).unwrap();
    file.write_all(b"TAIL").unwrap();
    drop(file);
    let storage = Storage::open_in_memory().await.unwrap();
    let router = Arc::new(OnceCell::new());
    router
        .set(vibe_cs_application::build_dispatcher(
            vibe_cs_application::AppState::new(storage.clone(), directory.path().to_owned()),
        ))
        .unwrap();
    let bridge = DesktopBridge::new(router);
    let project = bridge.dispatch(DesktopCall {
        method:DesktopMethod::Post,path:"/projects".to_owned(),
        body:Some(serde_json::json!({"name":"Large export transport","width":1920,"height":1080,"fps":60,"source_demo_ids":[]})),
    }).await.unwrap();
    let project_id = uuid::Uuid::parse_str(project["id"].as_str().unwrap()).unwrap();
    let id = uuid::Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: ExportJob {
                id,
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 180.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: path.to_string_lossy().into_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .unwrap();
    let uri = format!("http://vibe-cs-media.localhost/outputs/export/{id}/stream");
    let response = bridge
        .dispatch_media(
            Request::builder()
                .uri(&uri)
                .header(header::RANGE, "bytes=0-")
                .body(Vec::new())
                .unwrap(),
        )
        .await;
    assert_eq!(
        response.status(),
        StatusCode::PARTIAL_CONTENT,
        "large Media GET failed: {}",
        String::from_utf8_lossy(response.body())
    );
    assert_eq!(response.body().len(), 8 * 1024 * 1024);
    assert_eq!(&response.body()[..4], b"HEAD");
    assert_eq!(
        response.headers()[header::CONTENT_RANGE],
        format!("bytes 0-8388607/{length}")
    );
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "8388608");
    assert!(
        !response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );

    let head = bridge
        .dispatch_media(
            Request::builder()
                .method(Method::HEAD)
                .uri(&uri)
                .body(Vec::new())
                .unwrap(),
        )
        .await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.body().len(), 0);
    assert_eq!(head.headers()[header::CONTENT_LENGTH], length.to_string());
    let tail = bridge
        .dispatch_media(
            Request::builder()
                .uri(&uri)
                .header(header::RANGE, "bytes=-4")
                .body(Vec::new())
                .unwrap(),
        )
        .await;
    assert_eq!(tail.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(tail.body(), b"TAIL");
    assert_eq!(
        tail.headers()[header::CONTENT_RANGE],
        format!("bytes {}-{}/{length}", length - 4, length - 1)
    );
}

#[tokio::test]
async fn binary_bridge_asks_for_scenes_and_players_and_carries_one_of_the_largest_size() {
    use std::sync::Arc;

    use axum::{Router, http::HeaderMap, http::header, routing::get};
    use tokio::sync::OnceCell;

    let scene = |size: usize| get(move || async move { vec![0_u8; size] });
    let limit = MAXIMUM_BINARY_RESPONSE_BYTES;
    let router = Router::new()
        .route(
            "/api/accept",
            get(|headers: HeaderMap| async move {
                headers[header::ACCEPT].to_str().unwrap().to_owned()
            }),
        )
        .route("/api/largest", scene(limit))
        .route("/api/oversized", scene(limit + 1));
    let bridge = DesktopBridge::new(Arc::new(OnceCell::new_with(Some(router))));

    let accept = bridge.dispatch_binary("/accept").await.unwrap();
    assert_eq!(
        accept,
        b"application/vnd.vibe-cs.replay, application/octet-stream"
    );
    assert_eq!(
        bridge.dispatch_binary("/largest").await.unwrap().len(),
        limit
    );
    assert!(bridge.dispatch_binary("/oversized").await.is_err());
}

#[test]
fn command_paths_are_local_and_private() {
    let valid = DesktopCall {
        method: DesktopMethod::Get,
        path: "/config".to_owned(),
        body: None,
    };
    assert_eq!(valid.internal_uri().expect("valid path"), "/api/config");
    assert_eq!(
        internal_uri("/source-assets/weapons/7?role=firstperson&kit=44")
            .expect("player asset query"),
        "/api/source-assets/weapons/7?role=firstperson&kit=44"
    );

    for path in [
        "/api/health",
        "https://example.test/health",
        "/demos//health",
    ] {
        let invalid = DesktopCall {
            method: DesktopMethod::Get,
            path: path.to_owned(),
            body: None,
        };
        assert!(matches!(
            invalid.internal_uri(),
            Err(DesktopCommandError { status: 400, .. })
        ));
    }
}

#[test]
fn media_paths_cannot_escape_the_managed_namespace() {
    const ID: &str = "2f872494-53ca-46c4-967a-f7e63ec60116";
    let valid: Uri = format!("http://vibe-cs-media.localhost/media/assets/{ID}/stream?x=1")
        .parse()
        .expect("valid URI");
    assert_eq!(
        media_uri(&valid).expect("valid media URI").to_string(),
        format!("/api/media/assets/{ID}/stream?x=1")
    );
    for path in [
        format!("/recorded-clips/{ID}/stream"),
        format!("/media/assets/{ID}/thumbnail?time=1&width=320&height=180"),
        format!("/media/assets/{ID}/proxy/stream"),
        format!("/editor/packages/{ID}/download"),
        format!("/outputs/recording/{ID}/stream"),
        format!("/outputs/export/{ID}/stream"),
        "/players/76561198000000001/avatar".to_owned(),
        "/cosmetics/catalog/items/7/paint-kits/600/image".to_owned(),
        "/maps/de_mirage/radar".to_owned(),
    ] {
        let valid: Uri = format!("http://vibe-cs-media.localhost{path}")
            .parse()
            .expect("valid URI");
        assert!(media_uri(&valid).is_ok(), "unexpectedly blocked {path}");
    }
    for invalid in [
        // A kind outside the two the outputs route knows: the allowlist
        // matches the exact words, not "some segment here".
        "http://vibe-cs-media.localhost/outputs/anything/2f872494-53ca-46c4-967a-f7e63ec60116/stream",
        "http://vibe-cs-media.localhost/api/external/file",
        "http://vibe-cs-media.localhost/recording/plans/2f872494-53ca-46c4-967a-f7e63ec60116/execute",
        "http://vibe-cs-media.localhost/config",
        "http://vibe-cs-media.localhost/media/assets/not-a-uuid/stream",
        "http://vibe-cs-media.localhost/maps/../radar",
    ] {
        let invalid: Uri = invalid.parse().expect("valid URI");
        assert!(
            media_uri(&invalid).is_err(),
            "unexpectedly allowed {invalid}"
        );
    }
}

#[test]
fn media_protocol_is_read_only() {
    assert!(validate_media_method(&Method::GET).is_ok());
    assert!(validate_media_method(&Method::HEAD).is_ok());
    assert!(validate_media_method(&Method::POST).is_err());
    assert!(validate_media_method(&Method::DELETE).is_err());
}

#[test]
fn upload_file_names_round_trip_utf8_hex() {
    assert_eq!(
        decode_hex("e6b58be8af952e64656d").expect("UTF-8 name"),
        "测试.dem"
    );
    assert!(decode_hex("not-hex").is_err());
}
