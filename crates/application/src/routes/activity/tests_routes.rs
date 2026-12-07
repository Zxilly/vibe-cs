use axum::{
    body::{Body, to_bytes},
    http::Request,
    response::IntoResponse as _,
};
use chrono::Utc;
use tower::ServiceExt as _;
use vibe_cs_domain::{JobFailureCode, JobStatus};
use vibe_cs_storage::ExportJobRecord;

use super::*;

async fn create_export_project(storage: &vibe_cs_storage::Storage) -> Uuid {
    let now = Utc::now();
    let id = Uuid::new_v4();
    let track_id = Uuid::new_v4();
    storage
        .create_project(vibe_cs_domain::Project {
            id,
            name: "Export owner".to_owned(),
            revision: 1,
            document: vibe_cs_domain::EditingDocument {
                width: 1920,
                height: 1080,
                fps: 60,
                duration_seconds: 0.0,
                story_track_id: track_id,
                tracks: vec![vibe_cs_domain::TimelineTrack {
                    id: track_id,
                    name: "Story".to_owned(),
                    kind: vibe_cs_domain::TrackKind::Video,
                    order: 0,
                    muted: false,
                    solo: false,
                    volume: 1.0,
                    pan: 0.0,
                    keyframes: Vec::new(),
                    locked: false,
                    hidden: false,
                    clips: Vec::new(),
                }],
                markers: Vec::new(),
                settings: vibe_cs_domain::EditingDocumentSettings::default(),
            },
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("export Project");
    id
}

#[tokio::test]
async fn exact_activity_route_returns_the_requested_authoritative_row() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let job_id = Uuid::new_v4();
    let project_id = create_export_project(&storage).await;
    storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: vibe_cs_domain::ExportJob {
                id: job_id,
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: "C:/exports/exact.mp4".to_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("export job");
    let state = AppState::new(storage, directory.path().to_path_buf());

    let exact = get_activity(
        State(state.clone()),
        Path(("export".to_owned(), job_id.to_string())),
    )
    .await
    .expect("exact activity")
    .0;
    assert_eq!(exact.id, format!("export:{job_id}"));
    assert_eq!(exact.job_id.as_deref(), Some(job_id.to_string().as_str()));
    assert_eq!(exact.subject.as_deref(), Some("Export owner · r1"));

    let missing = get_activity(
        State(state.clone()),
        Path(("recording".to_owned(), job_id.to_string())),
    )
    .await
    .expect_err("same UUID in another kind must not match");
    assert_eq!(
        missing.into_response().status(),
        axum::http::StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_failed_job_carries_a_classified_reason_beside_its_message() {
    // §10 gap: 「11 输出与任务记录」 draws 「失败 · 磁盘空间不足」 and offers
    // 重试 only where a retry could work. Free text could drive neither.
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let job_id = Uuid::new_v4();
    let project_id = create_export_project(&storage).await;
    storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: vibe_cs_domain::ExportJob {
                id: job_id,
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: JobStatus::Failed,
                progress: 0.4,
                output_path: "C:/exports/full-disk.mp4".to_owned(),
                error: Some("I/O error for C:/exports: no space left".to_owned()),
                error_code: Some(JobFailureCode::DiskFull),
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("export job");
    let state = AppState::new(storage, directory.path().to_path_buf());

    let activity = get_activity(
        State(state),
        Path(("export".to_owned(), job_id.to_string())),
    )
    .await
    .expect("activity")
    .0;

    let failure = activity.failure.expect("classified failure");
    assert_eq!(failure.code, JobFailureCode::DiskFull);
    // Not retryable: the retry would fail the same way, and the artboard's
    // own sentence is 「释放 4.2 GB 后可重试」 — an instruction first.
    assert!(!failure.retryable);
    // The message survives beside it; the code does not replace it.
    assert!(
        activity
            .error
            .is_some_and(|error| error.contains("no space left"))
    );
}

#[tokio::test]
async fn an_ordinary_completed_job_has_no_failure_at_all() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let job_id = Uuid::new_v4();
    let project_id = create_export_project(&storage).await;
    storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: vibe_cs_domain::ExportJob {
                id: job_id,
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: "C:/exports/fine.mp4".to_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("export job");
    let state = AppState::new(storage, directory.path().to_path_buf());

    let activity = get_activity(
        State(state),
        Path(("export".to_owned(), job_id.to_string())),
    )
    .await
    .expect("activity")
    .0;
    assert!(activity.failure.is_none());
}

#[tokio::test]
async fn exact_activity_route_rejects_retired_or_malformed_locators() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let state = AppState::new(
        vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage"),
        directory.path().to_path_buf(),
    );

    for (kind, id) in [
        ("analyses", Uuid::new_v4().to_string()),
        ("analysis", "not-a-uuid".to_owned()),
        ("analysis", Uuid::new_v4().to_string().to_uppercase()),
        ("analysis", Uuid::new_v4().simple().to_string()),
    ] {
        let error = get_activity(State(state.clone()), Path((kind.to_owned(), id)))
            .await
            .expect_err("invalid locator must fail closed");
        assert_eq!(
            error.into_response().status(),
            axum::http::StatusCode::BAD_REQUEST
        );
    }
}

#[tokio::test]
async fn cancelled_activity_filter_and_summary_are_exposed_by_http() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let demo_id = Uuid::new_v4();
    storage
        .put_demo(vibe_cs_domain::DemoRecord {
            id: demo_id,
            path: "C:/demos/cancelled.dem".to_owned(),
            file_name: "cancelled.dem".to_owned(),
            display_name: "Cancelled analysis".to_owned(),
            source: "local".to_owned(),
            status: vibe_cs_domain::DemoStatus::Discovered,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: Vec::new(),
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 512,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .expect("demo");
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage.cancel_analysis_run(run_id).await.unwrap();
    let dispatcher =
        crate::build_dispatcher(AppState::new(storage, directory.path().to_path_buf()));

    let response = dispatcher
        .oneshot(
            Request::builder()
                .uri("/api/activities?kind=analysis&state=cancelled")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(body["total"], 1);
    assert_eq!(body["summary"]["cancelled"], 1);
    assert_eq!(
        body["summary"]["total"].as_u64().unwrap(),
        body["summary"]["active"].as_u64().unwrap()
            + body["summary"]["failed"].as_u64().unwrap()
            + body["summary"]["completed"].as_u64().unwrap()
            + body["summary"]["cancelled"].as_u64().unwrap()
    );
    assert_eq!(body["items"][0]["status"], "cancelled");
}

#[tokio::test]
async fn dismiss_and_clear_activity_routes_update_feed_and_sanitize_errors() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let project_id = create_export_project(&storage).await;
    let failed_id = Uuid::new_v4();
    let completed_id = Uuid::new_v4();
    let active_id = Uuid::new_v4();
    for (id, status, error) in [
        (
            failed_id,
            JobStatus::Failed,
            Some(r"cannot open \\?\C:\Users\alice\demo.dem".to_owned()),
        ),
        (completed_id, JobStatus::Completed, None),
        (active_id, JobStatus::Running, None),
    ] {
        storage
            .put_export_job(ExportJobRecord {
                kind: "project".to_owned(),
                job: vibe_cs_domain::ExportJob {
                    id,
                    project_id,
                    project_revision: 1,
                    range_start_seconds: 0.0,
                    range_end_seconds: 1.0,
                    status,
                    progress: if status == JobStatus::Completed {
                        1.0
                    } else {
                        0.1
                    },
                    output_path: format!("C:/exports/{id}.mp4"),
                    error,
                    error_code: None,
                    created_at: now,
                    updated_at: now,
                },
            })
            .await
            .expect("export job");
    }

    let state = AppState::new(storage, directory.path().to_path_buf());
    let app = router().with_state(state.clone());

    // Stored verbatim paths are sanitized in activity responses.
    let exact = get_activity(
        State(state.clone()),
        Path(("export".to_owned(), failed_id.to_string())),
    )
    .await
    .expect("get failed export")
    .0;
    assert_eq!(
        exact.error.as_deref(),
        Some(r"cannot open C:\Users\alice\demo.dem")
    );

    // Dismiss missing -> 404.
    let missing_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/activities/export/{}", Uuid::new_v4()))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(missing_response.status(), StatusCode::NOT_FOUND);

    // Dismiss active -> 409.
    let conflict_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/activities/export/{active_id}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(conflict_response.status(), StatusCode::CONFLICT);

    // Dismiss failed -> 204.
    let dismiss_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/activities/export/{failed_id}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(dismiss_response.status(), StatusCode::NO_CONTENT);

    // Clear completed -> 200 { cleared: 1 }.
    let clear_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/activities/clear")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"state":"completed"}"#))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(clear_response.status(), StatusCode::OK);
    let clear_bytes = to_bytes(clear_response.into_body(), 1024 * 64)
        .await
        .expect("body");
    let clear_json: serde_json::Value = serde_json::from_slice(&clear_bytes).expect("clear json");
    assert_eq!(clear_json["cleared"], 1);

    // Feed summary now only counts the active export.
    let feed_response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/activities")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(feed_response.status(), StatusCode::OK);
    let feed_bytes = to_bytes(feed_response.into_body(), 1024 * 64)
        .await
        .expect("body");
    let feed_json: serde_json::Value = serde_json::from_slice(&feed_bytes).expect("feed json");
    assert_eq!(feed_json["summary"]["total"], 1);
    assert_eq!(feed_json["summary"]["active"], 1);
    assert_eq!(feed_json["summary"]["failed"], 0);
    assert_eq!(feed_json["summary"]["completed"], 0);
}
