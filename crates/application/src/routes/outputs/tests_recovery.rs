use axum::{Json, extract::State};
use chrono::Utc;
use tokio::fs;
use uuid::Uuid;
use vibe_cs_domain::{ExportJob, JobStatus};
use vibe_cs_storage::ExportJobRecord;

use crate::{ApiJson, ApiQuery};

use super::{
    EXPORTS_DIRECTORY, PREVIEWS_DIRECTORY, RECORDINGS_DIRECTORY, TRASH_DIRECTORY,
    cleanup::{
        CleanupMissingRequest, cleanup_missing_outputs, cleanup_staged_outputs,
        scan_recovery_outputs,
    },
    filesystem::ManagedRoots,
    listing::{list_all_outputs, list_outputs, resolve_output_path},
    tests_mutations::Fixture,
    types::{OutputAvailability, OutputKind, OutputListQuery},
};

#[tokio::test]
async fn cleanup_keeps_active_missing_exports() {
    let fixture = Fixture::new().await;
    let now = Utc::now();
    let id = Uuid::new_v4();
    let project_id = fixture.project().await;
    fixture
        .state
        .storage
        .put_export_job(ExportJobRecord {
            kind: "project".to_owned(),
            job: ExportJob {
                id,
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: JobStatus::Running,
                progress: 0.5,
                output_path: fixture
                    .root
                    .path()
                    .join(EXPORTS_DIRECTORY)
                    .join("pending.mp4")
                    .to_string_lossy()
                    .into_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("put export");
    let roots = ManagedRoots::discover(fixture.root.path())
        .await
        .expect("managed roots");
    let (items, scan_limited) = list_all_outputs(&fixture.state, &roots, None, None)
        .await
        .expect("list outputs");

    assert!(!scan_limited);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].availability, OutputAvailability::Missing);
    assert_eq!(items[0].project_revision, Some(1));
    assert!(!items[0].mutable);
    assert!(
        fixture
            .state
            .storage
            .get_export_job(id)
            .await
            .expect("storage")
            .is_some()
    );
}

#[tokio::test]
async fn recovery_scan_counts_what_the_cleanups_would_remove_without_removing_it() {
    let fixture = Fixture::new().await;
    let present = fixture.recorded_clip("present.mp4").await;
    let missing_path = fixture
        .root
        .path()
        .join(RECORDINGS_DIRECTORY)
        .join("gone.mp4");
    let missing = fixture
        .put_clip(missing_path.to_string_lossy().into_owned(), "Gone")
        .await;
    let trash = fixture.root.path().join(TRASH_DIRECTORY);
    fs::create_dir_all(&trash).await.expect("trash directory");
    fs::write(trash.join("a.pending-delete"), b"12345")
        .await
        .expect("staged file");
    fs::write(trash.join("b.pending-delete"), b"123")
        .await
        .expect("staged file");
    fs::create_dir_all(trash.join("nested"))
        .await
        .expect("nested directory");

    let scan = scan_recovery_outputs(State(fixture.state.clone()))
        .await
        .expect("scan")
        .0;

    assert_eq!(scan.staged.files, 2);
    assert_eq!(scan.staged.bytes, 8);
    assert!(!scan.staged.scan_limited);
    assert_eq!(scan.missing.records, 1);
    assert!(!scan.missing.scan_limited);
    // A scan is a read: the files and the records are all still there.
    assert!(trash.join("a.pending-delete").exists());
    assert!(
        fixture
            .state
            .storage
            .get_recorded_clip(missing.id)
            .await
            .expect("storage")
            .is_some()
    );

    let cleaned = cleanup_staged_outputs(State(fixture.state.clone()))
        .await
        .expect("cleanup staged")
        .0;
    assert_eq!(cleaned.deleted, 2);
    assert_eq!(cleaned.failed, 1);
    let cleaned = cleanup_missing_outputs(
        State(fixture.state.clone()),
        ApiJson(CleanupMissingRequest::default()),
    )
    .await
    .expect("cleanup missing")
    .0;
    assert_eq!(cleaned.inspected, 2);
    assert_eq!(cleaned.deleted, 1);
    assert!(
        fixture
            .state
            .storage
            .get_recorded_clip(present.id)
            .await
            .expect("storage")
            .is_some()
    );

    let scan = scan_recovery_outputs(State(fixture.state.clone()))
        .await
        .expect("scan")
        .0;
    assert_eq!(scan.staged.files, 0);
    assert_eq!(scan.missing.records, 0);
}

#[tokio::test]
async fn render_previews_stream_by_exact_id_but_never_enter_the_finished_output_library() {
    let fixture = Fixture::new().await;
    let preview_dir = fixture.root.path().join(PREVIEWS_DIRECTORY);
    fs::create_dir_all(&preview_dir)
        .await
        .expect("preview directory");
    let source = preview_dir.join("preview.mp4");
    fs::write(&source, b"preview").await.expect("preview file");
    let id = Uuid::new_v4();
    let project_id = fixture.project().await;
    let now = Utc::now();
    fixture
        .state
        .storage
        .put_export_job(ExportJobRecord {
            kind: "project_preview".to_owned(),
            job: ExportJob {
                id,
                project_id,
                project_revision: 1,
                range_start_seconds: 1.0,
                range_end_seconds: 3.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: source.to_string_lossy().into_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("put preview");
    let roots = ManagedRoots::discover(fixture.root.path())
        .await
        .expect("managed roots");
    let (items, _) = list_all_outputs(&fixture.state, &roots, Some(OutputKind::Export), None)
        .await
        .expect("list outputs");
    assert_eq!(items.len(), 0);
    assert_eq!(
        resolve_output_path(&fixture.state, "export", &id.to_string())
            .await
            .expect("preview stream path"),
        source.to_string_lossy()
    );
}

#[tokio::test]
async fn project_outputs_are_filtered_before_pagination() {
    let fixture = Fixture::new().await;
    let selected = fixture.project().await;
    let other = fixture.project().await;
    for (index, project_id) in [selected, other].into_iter().enumerate() {
        let now = Utc::now() + chrono::Duration::seconds(i64::try_from(index).unwrap());
        fixture
            .state
            .storage
            .put_export_job(ExportJobRecord {
                kind: "project".to_owned(),
                job: ExportJob {
                    id: Uuid::new_v4(),
                    project_id,
                    project_revision: 1,
                    range_start_seconds: 0.0,
                    range_end_seconds: 3.0,
                    status: JobStatus::Completed,
                    progress: 1.0,
                    output_path: String::new(),
                    error: None,
                    error_code: None,
                    created_at: now,
                    updated_at: now,
                },
            })
            .await
            .expect("export record");
    }
    let Json(page) = list_outputs(
        State(fixture.state.clone()),
        ApiQuery(OutputListQuery {
            project_id: Some(selected),
            kind: Some(OutputKind::Export),
            page: Some(1),
            page_size: Some(1),
            ..OutputListQuery::default()
        }),
    )
    .await
    .expect("project outputs");
    assert_eq!(page.total, 1);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].project_id, Some(selected));
}
