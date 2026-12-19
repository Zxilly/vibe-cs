use super::{
    ActivityKind, ActivityQuery, ActivitySource, ActivityState, Storage, StorageError,
    analysis_demo, complete_analysis, create_export_project,
};
use crate::ExportJobRecord;

#[tokio::test]
async fn analysis_retryability_matches_start_claim_lifecycle_preconditions() {
    for status in [
        vibe_cs_domain::DemoStatus::Indexing,
        vibe_cs_domain::DemoStatus::Analyzing,
    ] {
        let storage = Storage::open_in_memory().await.expect("open storage");
        let demo_id = uuid::Uuid::new_v4();
        storage
            .put_demo(analysis_demo(
                demo_id,
                vibe_cs_domain::DemoStatus::Discovered,
            ))
            .await
            .unwrap();
        let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
        storage
            .fail_analysis_run(
                run_id,
                "fixture failure".to_owned(),
                vibe_cs_domain::JobFailureCode::Unknown,
            )
            .await
            .unwrap();
        storage.set_demo_status(demo_id, status).await.unwrap();

        let page = storage
            .query_activities(ActivityQuery {
                project_id: None,
                search: Some(format!("analysis:{run_id}")),
                kind: Some(ActivityKind::Analysis),
                state: Some(ActivityState::Failed),
                page: 1,
                page_size: 10,
            })
            .await
            .unwrap();
        assert!(matches!(
            page.items.as_slice(),
            [ActivitySource::Analysis {
                run,
                retryable: false,
                ..
            }] if run.id == run_id
        ));
    }
}

#[tokio::test]
async fn completed_analysis_activity_loses_result_availability_when_projection_is_deleted() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = uuid::Uuid::new_v4();
    storage
        .put_demo(analysis_demo(
            demo_id,
            vibe_cs_domain::DemoStatus::Discovered,
        ))
        .await
        .unwrap();
    let run_id = complete_analysis(&storage, demo_id).await;
    let query = ActivityQuery {
        project_id: None,
        search: Some(format!("analysis:{run_id}")),
        kind: Some(ActivityKind::Analysis),
        state: Some(ActivityState::Completed),
        page: 1,
        page_size: 10,
    };

    let available = storage.query_activities(query.clone()).await.unwrap();
    assert!(matches!(
        available.items.as_slice(),
        [ActivitySource::Analysis {
            run,
            result_available: true,
            ..
        }] if run.id == run_id
    ));

    assert!(storage.delete_analysis(demo_id).await.unwrap());
    let unavailable = storage.query_activities(query).await.unwrap();
    assert!(matches!(
        unavailable.items.as_slice(),
        [ActivitySource::Analysis {
            run,
            retryable: false,
            result_available: false,
            ..
        }] if run.id == run_id
    ));
}

#[tokio::test]
async fn activity_query_rejects_unbounded_or_invalid_storage_pages() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    for query in [
        ActivityQuery {
            project_id: None,
            search: None,
            kind: None,
            state: None,
            page: 0,
            page_size: 50,
        },
        ActivityQuery {
            project_id: None,
            search: None,
            kind: None,
            state: None,
            page: 10_001,
            page_size: 50,
        },
        ActivityQuery {
            project_id: None,
            search: None,
            kind: None,
            state: None,
            page: 1,
            page_size: 101,
        },
    ] {
        assert!(matches!(
            storage.query_activities(query).await,
            Err(StorageError::Domain(
                vibe_cs_domain::DomainError::InvalidInput(_)
            ))
        ));
    }
}

#[tokio::test]
async fn dismiss_and_clear_terminal_activities_hide_history_without_breaking_direct_links() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let now = chrono::Utc::now();
    let project_id = create_export_project(&storage).await;

    let active_export_id = uuid::Uuid::new_v4();
    let failed_export_id = uuid::Uuid::new_v4();
    let completed_export_id = uuid::Uuid::new_v4();
    for (id, status) in [
        (active_export_id, vibe_cs_domain::JobStatus::Running),
        (failed_export_id, vibe_cs_domain::JobStatus::Failed),
        (completed_export_id, vibe_cs_domain::JobStatus::Completed),
    ] {
        storage
            .put_export_job(ExportJobRecord {
                kind: "project".to_owned(),
                job: vibe_cs_domain::ExportJob {
                    id,
                    project_id,
                    project_revision: 1,
                    range_start_seconds: 0.0,
                    range_end_seconds: 2.0,
                    status,
                    progress: if status == vibe_cs_domain::JobStatus::Completed {
                        1.0
                    } else {
                        0.2
                    },
                    output_path: format!("C:/exports/{id}.mp4"),
                    error: (status == vibe_cs_domain::JobStatus::Failed)
                        .then(|| "export failed".to_owned()),
                    error_code: None,
                    created_at: now,
                    updated_at: now,
                },
            })
            .await
            .expect("put export job");
    }

    let demo_id = uuid::Uuid::new_v4();
    storage
        .put_demo(analysis_demo(demo_id, vibe_cs_domain::DemoStatus::Ready))
        .await
        .expect("put demo");
    let interrupted_run_id = storage
        .start_analysis_run(demo_id)
        .await
        .expect("start run")
        .run
        .id;
    storage
        .recover_orphaned_analysis_runs()
        .await
        .expect("interrupt run");

    // Missing activity returns Ok(false).
    assert!(
        !storage
            .dismiss_activity("export", uuid::Uuid::new_v4())
            .await
            .expect("dismiss missing")
    );

    // Active activity cannot be dismissed.
    assert!(matches!(
        storage.dismiss_activity("export", active_export_id).await,
        Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
            _
        )))
    ));

    // Dismiss one failed export: disappears from feed and summary, still readable via get_activity.
    assert!(
        storage
            .dismiss_activity("export", failed_export_id)
            .await
            .expect("dismiss failed export")
    );
    assert!(
        storage
            .get_activity(ActivityKind::Export, failed_export_id)
            .await
            .expect("get dismissed export")
            .is_some()
    );

    let after_dismiss = storage
        .query_activities(ActivityQuery {
            project_id: None,
            search: None,
            kind: None,
            state: None,
            page: 1,
            page_size: 20,
        })
        .await
        .expect("query after dismiss");
    assert_eq!(after_dismiss.total, 3);
    assert_eq!(after_dismiss.summary.total, 3);
    assert_eq!(after_dismiss.summary.active, 1);
    assert_eq!(after_dismiss.summary.failed, 1);
    assert_eq!(after_dismiss.summary.completed, 1);

    // Clear failed activities: hides the interrupted analysis run (mapped to failed), keeps completed + active.
    let cleared_failed = storage
        .clear_terminal_activities(Some("failed"))
        .await
        .expect("clear failed");
    assert_eq!(cleared_failed, 1);

    let after_clear_failed = storage
        .query_activities(ActivityQuery {
            project_id: None,
            search: None,
            kind: None,
            state: None,
            page: 1,
            page_size: 20,
        })
        .await
        .expect("query after clear failed");
    assert_eq!(after_clear_failed.summary.failed, 0);
    assert_eq!(after_clear_failed.summary.completed, 1);
    assert_eq!(after_clear_failed.summary.active, 1);
    assert!(
        storage
            .get_activity(ActivityKind::Analysis, interrupted_run_id)
            .await
            .expect("direct link to interrupted analysis")
            .is_some()
    );

    // Clear all remaining terminal activities: leaves only the active export.
    let cleared_all = storage
        .clear_terminal_activities(None)
        .await
        .expect("clear all terminal");
    assert_eq!(cleared_all, 1);
    let after_clear_all = storage
        .query_activities(ActivityQuery {
            project_id: Some(project_id),
            search: None,
            kind: None,
            state: None,
            page: 1,
            page_size: 20,
        })
        .await
        .expect("query project scoped after clear all");
    assert_eq!(after_clear_all.summary.total, 1);
    assert_eq!(after_clear_all.summary.active, 1);
    assert_eq!(after_clear_all.summary.completed, 0);
}
