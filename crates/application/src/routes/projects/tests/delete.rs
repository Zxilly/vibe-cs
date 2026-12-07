use axum::http::Method;
use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{ExportJob, JobStatus, ProjectEditLease};
use vibe_cs_storage::{ExportJobRecord, Storage};

use crate::AppState;

use super::super::PROJECT_RESOURCE;
use super::{call, dispatcher};

#[tokio::test]
async fn delete_project_removes_project_preserves_exported_files_and_publishes_event() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let directory = tempfile::tempdir().expect("temporary directory");
    let state = AppState::new(storage.clone(), directory.path().join("data"));
    let mut events = state.events.subscribe();
    let router = crate::build_dispatcher(state);

    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name":"Disposable",
            "width":1920,
            "height":1080,
            "fps":60,
            "source_demo_ids":[]
        })),
    )
    .await;
    let project_id =
        Uuid::parse_str(created["id"].as_str().expect("project id")).expect("project uuid");
    // Drain creation event.
    let created_event = events.recv().await.expect("created event");
    assert_eq!(created_event.resource, PROJECT_RESOURCE);
    assert_eq!(created_event.action, "created");

    let export_file = directory.path().join("exported.mp4");
    tokio::fs::write(&export_file, b"mp4")
        .await
        .expect("export file");
    let now = Utc::now();
    storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: ExportJob {
                id: Uuid::new_v4(),
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 5.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: export_file.to_string_lossy().into_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("put completed export");

    let (status, body) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}"),
        None,
    )
    .await;
    assert_eq!(status, 204);
    assert_eq!(body, Value::Null);
    assert!(export_file.exists());

    let deleted_event = events.recv().await.expect("deleted event");
    assert_eq!(deleted_event.resource, PROJECT_RESOURCE);
    assert_eq!(deleted_event.action, "deleted");
    assert_eq!(deleted_event.id, Some(project_id));

    let (get_status, _) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}"),
        None,
    )
    .await;
    assert_eq!(get_status, 404);
}

#[tokio::test]
async fn delete_project_returns_404_when_missing() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, _directory) = dispatcher(storage);

    let (status, body) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{}", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(body["code"], "not_found");
}

#[tokio::test]
async fn delete_project_returns_409_while_edit_lease_export_or_recording_is_active() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, _directory) = dispatcher(storage.clone());
    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name":"Busy",
            "width":1920,
            "height":1080,
            "fps":60,
            "source_demo_ids":[]
        })),
    )
    .await;
    let project_id =
        Uuid::parse_str(created["id"].as_str().expect("project id")).expect("project uuid");
    let now = Utc::now();

    let lease_id = Uuid::new_v4();
    storage
        .acquire_project_edit_lease(ProjectEditLease {
            id: lease_id,
            project_id,
            session_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            base_revision: 1,
            acquired_at: now,
            heartbeat_at: now,
        })
        .await
        .expect("acquire lease");
    let (lease_status, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}"),
        None,
    )
    .await;
    assert_eq!(lease_status, 409);
    assert!(
        storage
            .release_project_edit_lease(project_id, lease_id)
            .await
            .expect("release lease")
    );

    let export_id = Uuid::new_v4();
    let export_record = |status| ExportJobRecord {
        kind: "project".to_owned(),
        job: ExportJob {
            id: export_id,
            project_id,
            project_revision: 1,
            range_start_seconds: 0.0,
            range_end_seconds: 5.0,
            status,
            progress: 0.0,
            output_path: "C:/exports/busy.mp4".to_owned(),
            error: None,
            error_code: None,
            created_at: now,
            updated_at: now,
        },
    };
    storage
        .put_export_job(export_record(JobStatus::Queued))
        .await
        .expect("put export");
    let (export_status, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}"),
        None,
    )
    .await;
    assert_eq!(export_status, 409);
    storage
        .put_export_job(export_record(JobStatus::Completed))
        .await
        .expect("complete export");

    let recording_id = Uuid::new_v4();
    let recording_job = |status| vibe_cs_domain::RecordingJob {
        id: recording_id,
        retry_of: None,
        status,
        items: Vec::new(),
        current_index: 0,
        progress: 0.0,
        message: String::new(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };
    storage
        .put_recording_job(recording_job(JobStatus::Running))
        .await
        .expect("put recording");
    storage
        .bind_project_recording_run(recording_id, project_id)
        .await
        .expect("bind recording");
    let (recording_status, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}"),
        None,
    )
    .await;
    assert_eq!(recording_status, 409);
    storage
        .put_recording_job(recording_job(JobStatus::Cancelled))
        .await
        .expect("cancel recording");

    let (delete_status, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}"),
        None,
    )
    .await;
    assert_eq!(delete_status, 204);
}
