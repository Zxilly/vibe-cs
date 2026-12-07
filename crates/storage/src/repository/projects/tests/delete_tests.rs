use chrono::Utc;
use rusqlite::params;
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, ProjectChangeAuthor, ProjectEditLease, ProjectEditOperation, ProjectPatch,
    ProjectPatchScope,
};

use super::project;
use crate::{Storage, StorageError};

#[tokio::test]
async fn delete_project_removes_project_and_owned_records_including_reverted_change_groups() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let created = storage.create_project(project()).await.expect("create");
    let group_id = Uuid::from_u128(150);
    let (updated, _) = storage
        .apply_project_patch(
            ProjectPatch {
                project_id: created.id,
                base_revision: 1,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Rename".to_owned(),
                operations: vec![ProjectEditOperation::RenameProject {
                    name: "Renamed".to_owned(),
                }],
            },
            group_id,
            Utc::now(),
        )
        .await
        .expect("patch");
    storage
        .revert_project_change_group(
            created.id,
            group_id,
            updated.revision,
            ProjectChangeAuthor::Human,
            Uuid::from_u128(151),
            Utc::now(),
        )
        .await
        .expect("revert");

    let now = Utc::now();
    let owned_asset_id = Uuid::from_u128(152);
    let shared_asset_id = Uuid::from_u128(153);
    for (id, project_id, name) in [
        (owned_asset_id, Some(created.id), "project-music.wav"),
        (shared_asset_id, None, "library-music.wav"),
    ] {
        storage
            .put_asset(vibe_cs_domain::MediaAsset {
                id,
                project_id,
                path: format!("C:/media/{name}"),
                name: name.to_owned(),
                kind: "audio".to_owned(),
                duration_seconds: Some(5.0),
                width: None,
                height: None,
                file_size: 4,
                has_audio: true,
                proxy_path: None,
                proxy_status: vibe_cs_domain::MediaProxyStatus::NotRequested,
                waveform: None,
                metadata_status: vibe_cs_domain::MediaMetadataStatus::Ready,
                markers: Vec::new(),
                created_at: now,
            })
            .await
            .expect("put asset");
    }

    let export_id = Uuid::from_u128(154);
    storage
        .put_export_job(crate::ExportJobRecord {
            kind: "project".to_owned(),
            job: vibe_cs_domain::ExportJob {
                id: export_id,
                project_id: created.id,
                project_revision: 3,
                range_start_seconds: 0.0,
                range_end_seconds: 5.0,
                status: vibe_cs_domain::JobStatus::Completed,
                progress: 1.0,
                output_path: "C:/exports/done.mp4".to_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("put export");

    let recording_id = Uuid::from_u128(155);
    storage
        .put_recording_job(vibe_cs_domain::RecordingJob {
            id: recording_id,
            retry_of: None,
            status: vibe_cs_domain::JobStatus::Completed,
            items: Vec::new(),
            current_index: 0,
            progress: 1.0,
            message: String::new(),
            outputs: Vec::new(),
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("put recording");
    storage
        .bind_project_recording_run(recording_id, created.id)
        .await
        .expect("bind recording");

    assert!(
        storage
            .delete_project(created.id)
            .await
            .expect("delete project")
    );
    assert_eq!(storage.get_project(created.id).await.expect("read"), None);
    assert_eq!(
        storage
            .list_project_change_groups(created.id, 100)
            .await
            .expect("change groups"),
        Vec::new()
    );
    assert_eq!(
        storage
            .get_asset(owned_asset_id)
            .await
            .expect("owned asset"),
        None
    );
    assert!(
        storage
            .get_asset(shared_asset_id)
            .await
            .expect("shared asset")
            .is_some()
    );
    assert_eq!(
        storage.get_export_job(export_id).await.expect("export"),
        None
    );
    assert_eq!(
        storage
            .get_project_recording_run(recording_id)
            .await
            .expect("recording binding"),
        None
    );
    assert!(
        storage
            .get_recording_job(recording_id)
            .await
            .expect("recording job stays")
            .is_some()
    );
}

#[tokio::test]
async fn delete_project_returns_false_for_unknown_project() {
    let storage = Storage::open_in_memory().await.expect("storage");
    assert!(
        !storage
            .delete_project(Uuid::from_u128(999))
            .await
            .expect("delete missing")
    );
}

#[tokio::test]
async fn delete_project_rejects_active_edit_lease_and_allows_stale_lease() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let created = storage.create_project(project()).await.expect("create");
    storage
        .acquire_project_edit_lease(ProjectEditLease {
            id: Uuid::from_u128(160),
            project_id: created.id,
            session_id: Uuid::from_u128(161),
            turn_id: Uuid::from_u128(162),
            base_revision: created.revision,
            acquired_at: Utc::now(),
            heartbeat_at: Utc::now(),
        })
        .await
        .expect("acquire lease");

    let blocked = storage.delete_project(created.id).await;
    assert!(matches!(
        blocked,
        Err(StorageError::Domain(DomainError::Conflict(_)))
    ));
    assert!(
        storage
            .get_project(created.id)
            .await
            .expect("read")
            .is_some()
    );

    storage
        .run(move |connection| {
            connection.execute(
                "UPDATE project_edit_leases SET heartbeat_at = ?2 WHERE project_id = ?1",
                params![
                    created.id.to_string(),
                    (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
                ],
            )?;
            Ok(())
        })
        .await
        .expect("age lease");

    assert!(
        storage
            .delete_project(created.id)
            .await
            .expect("delete after stale lease")
    );
}

#[tokio::test]
async fn delete_project_rejects_active_export_and_recording_jobs() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let created = storage.create_project(project()).await.expect("create");
    let now = Utc::now();

    let export_id = Uuid::from_u128(170);
    let export_job = |status| crate::ExportJobRecord {
        kind: "project".to_owned(),
        job: vibe_cs_domain::ExportJob {
            id: export_id,
            project_id: created.id,
            project_revision: 1,
            range_start_seconds: 0.0,
            range_end_seconds: 5.0,
            status,
            progress: 0.25,
            output_path: "C:/exports/in-progress.mp4".to_owned(),
            error: None,
            error_code: None,
            created_at: now,
            updated_at: now,
        },
    };
    storage
        .put_export_job(export_job(vibe_cs_domain::JobStatus::Running))
        .await
        .expect("put running export");
    assert!(matches!(
        storage.delete_project(created.id).await,
        Err(StorageError::Domain(DomainError::Conflict(_)))
    ));
    storage
        .put_export_job(export_job(vibe_cs_domain::JobStatus::Cancelled))
        .await
        .expect("cancel export");

    let recording_id = Uuid::from_u128(171);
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
        .put_recording_job(recording_job(vibe_cs_domain::JobStatus::Queued))
        .await
        .expect("put queued recording");
    storage
        .bind_project_recording_run(recording_id, created.id)
        .await
        .expect("bind recording");
    assert!(matches!(
        storage.delete_project(created.id).await,
        Err(StorageError::Domain(DomainError::Conflict(_)))
    ));
    storage
        .put_recording_job(recording_job(vibe_cs_domain::JobStatus::Failed))
        .await
        .expect("fail recording");

    assert!(
        storage
            .delete_project(created.id)
            .await
            .expect("delete once jobs are terminal")
    );
}
