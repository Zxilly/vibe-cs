use super::*;

#[tokio::test]
async fn terminal_attachment_retries_edit_lease_contention_without_an_activity_reader() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let state = AppState::new(storage.clone(), directory.path().to_owned());
    let project = recording_fixture(&storage).await;
    let job = completed_recording(&state, directory.path(), &project).await;
    let lease_id = Uuid::new_v4();
    storage
        .acquire_project_edit_lease(ProjectEditLease {
            id: lease_id,
            project_id: project.id,
            session_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            base_revision: project.revision,
            acquired_at: Utc::now(),
            heartbeat_at: Utc::now(),
        })
        .await
        .unwrap();
    state
        .reserve_recording_session(job.id, false)
        .await
        .unwrap();
    observe_recording(state.clone(), job.id).await;
    assert_eq!(
        *state.active_recording.lock().await,
        None,
        "capture ends even while attachment waits"
    );
    assert!(
        state
            .recording_materializations
            .lock()
            .await
            .contains(&job.id)
    );
    assert_eq!(
        storage
            .get_project(project.id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    storage
        .release_project_edit_lease(project.id, lease_id)
        .await
        .unwrap();
    storage
        .apply_project_patch(
            ProjectPatch {
                project_id: project.id,
                base_revision: 1,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Rename while attachment is waiting".to_owned(),
                operations: vec![ProjectEditOperation::RenameProject {
                    name: "Human name".to_owned(),
                }],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .unwrap();
    wait_for_owner(&state, job.id).await;
    let attached = storage.get_project(project.id).await.unwrap().unwrap();
    assert_eq!(attached.revision, 3);
    assert_eq!(attached.name, "Human name");
    assert!(
        matches!(attached.document.tracks[0].clips[0].material, TimelineClipMaterial::Take { take_id, .. } if take_id == job.outputs[0].id)
    );
    observe_recording(state, job.id).await;
    assert_eq!(
        storage
            .get_project(project.id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        3
    );
}

#[tokio::test]
async fn publication_owner_attaches_running_outputs_and_finishes_without_reads() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let state = AppState::new(storage.clone(), directory.path().to_owned());
    let project = recording_fixture(&storage).await;
    let mut job = completed_recording(&state, directory.path(), &project).await;
    job.status = JobStatus::Running;
    storage.put_recording_job(job.clone()).await.unwrap();
    observe_recording(state.clone(), job.id).await;
    assert_eq!(
        storage
            .get_project(project.id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert!(
        state
            .recording_materializations
            .lock()
            .await
            .contains(&job.id)
    );
    job.status = JobStatus::Failed;
    storage.put_recording_job(job.clone()).await.unwrap();
    wait_for_owner(&state, job.id).await;
    assert_eq!(
        storage
            .get_project(project.id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2
    );
}

#[tokio::test]
async fn startup_recovers_published_take_once_without_recording_or_activity_reads() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let old_state = AppState::new(storage.clone(), directory.path().to_owned());
    let project = recording_fixture(&storage).await;
    let job = completed_recording(&old_state, directory.path(), &project).await;
    drop(old_state);
    let restarted = AppState::new(storage.clone(), directory.path().to_owned());
    restarted
        .recover_recording_materializations()
        .await
        .unwrap();
    wait_for_owner(&restarted, job.id).await;
    let attached = storage.get_project(project.id).await.unwrap().unwrap();
    assert_eq!(attached.revision, 2);
    assert!(
        matches!(attached.document.tracks[0].clips[0].material, TimelineClipMaterial::Take { take_id, .. } if take_id == job.outputs[0].id)
    );
    restarted
        .recover_recording_materializations()
        .await
        .unwrap();
    assert_eq!(
        storage
            .get_project(project.id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2
    );
}

#[tokio::test]
async fn old_recording_completion_cannot_replace_a_new_take() {
    // Cover both an edited Capture Intent and explicit same-intent re-recording,
    // including an old completion that was not reconciled before the new one.
    for edit_intent in [true, false] {
        for attach_old_first in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
            let state = AppState::new(storage.clone(), directory.path().to_owned());
            let mut project = recording_fixture(&storage).await;
            let old = completed_recording(&state, directory.path(), &project).await;
            if attach_old_first {
                reconcile_project_recording(&state, old.id).await.unwrap();
                project = storage.get_project(project.id).await.unwrap().unwrap();
            }
            if edit_intent {
                project = hide_capture_hud(&state, project).await;
            }
            let new = completed_recording(&state, directory.path(), &project).await;
            reconcile_project_recording(&state, new.id).await.unwrap();
            let recorded = storage.get_project(project.id).await.unwrap().unwrap();
            assert!(matches!(recorded.document.tracks[0].clips[0].material,
                TimelineClipMaterial::Take {take_id, ..} if take_id == new.outputs[0].id));

            reconcile_project_recording(&state, old.id).await.unwrap();
            let replayed = storage.get_project(project.id).await.unwrap().unwrap();
            assert_eq!(
                replayed, recorded,
                "old completion overwrote new Take: edit={edit_intent}, attached={attach_old_first}"
            );

            let group = storage
                .list_project_change_groups(project.id, 1)
                .await
                .unwrap()
                .remove(0);
            let (undone, _) = storage
                .revert_project_change_group(
                    project.id,
                    group.id,
                    recorded.revision,
                    ProjectChangeAuthor::Human,
                    Uuid::new_v4(),
                    Utc::now(),
                )
                .await
                .unwrap();
            reconcile_project_recording(&state, new.id).await.unwrap();
            reconcile_project_recording(&state, old.id).await.unwrap();
            assert_eq!(
                storage.get_project(project.id).await.unwrap().unwrap(),
                undone,
                "reading a completed recording must not undo the user's revert"
            );
        }
    }
}

#[derive(Debug, Default)]
struct RecordingExportStub {
    started: std::sync::Arc<tokio::sync::Mutex<Vec<(String, ProjectRenderOptions)>>>,
}

#[async_trait::async_trait]
impl crate::ExportPort for RecordingExportStub {
    async fn start(
        &self,
        kind: &str,
        input: crate::PreparedProjectRender,
        request: ProjectRenderOptions,
    ) -> Result<vibe_cs_domain::ExportJob, DomainError> {
        let project = input.project();
        self.started
            .lock()
            .await
            .push((kind.to_owned(), request.clone()));
        let now = Utc::now();
        Ok(vibe_cs_domain::ExportJob {
            id: Uuid::new_v4(),
            project_id: project.id,
            project_revision: project.revision,
            range_start_seconds: request.range_start_seconds.unwrap_or(0.0),
            range_end_seconds: request
                .range_end_seconds
                .unwrap_or(project.document.duration_seconds),
            status: JobStatus::Running,
            progress: 0.0,
            output_path: "exports/chained.mp4".to_owned(),
            error: None,
            error_code: None,
            created_at: now,
            updated_at: now,
        })
    }

    async fn cancel(&self, _job_id: Uuid) -> Result<vibe_cs_domain::ExportJob, DomainError> {
        Err(DomainError::NotFound("export job".to_owned()))
    }

    async fn encoders(&self) -> Vec<String> {
        vec!["h264_mf".to_owned()]
    }
}

#[tokio::test]
async fn startup_recovers_persisted_export_chain_and_starts_chained_export() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let old_state = AppState::new(storage.clone(), directory.path().to_owned());
    let project = recording_fixture(&storage).await;
    let job = completed_recording(&old_state, directory.path(), &project).await;
    let now = Utc::now();
    storage
        .put_pending_export_chain(vibe_cs_domain::PendingExportChain {
            recording_job_id: job.id,
            project_id: project.id,
            base_revision: project.revision,
            encoder: "h264_mf".to_owned(),
            quality: 85,
            range_start_seconds: Some(0.5),
            range_end_seconds: Some(5.5),
            status: PendingExportChainStatus::WaitingForRecording,
            export_job_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();
    // Simulate process restart before Take attachment or export chaining ran.
    drop(old_state);

    let export_stub = std::sync::Arc::new(RecordingExportStub::default());
    let restarted = AppState::new(storage.clone(), directory.path().to_owned())
        .with_exports(export_stub.clone());
    restarted
        .recover_recording_materializations()
        .await
        .unwrap();
    wait_for_owner(&restarted, job.id).await;

    let started = export_stub.started.lock().await;
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].0, "project");
    assert_eq!(started[0].1.encoder, "h264_mf");
    assert_eq!(started[0].1.quality, 85);
    assert_eq!(started[0].1.range_start_seconds, Some(0.5));
    assert_eq!(started[0].1.range_end_seconds, Some(5.5));
    drop(started);

    let chain = storage
        .get_pending_export_chain(job.id)
        .await
        .unwrap()
        .expect("persisted export chain");
    assert_eq!(chain.status, PendingExportChainStatus::ExportStarted);
    assert!(chain.export_job_id.is_some());
    assert_eq!(chain.error, None);

    // Repeating recovery is idempotent and must never launch a second export.
    restarted
        .recover_recording_materializations()
        .await
        .unwrap();
    wait_for_owner(&restarted, job.id).await;
    assert_eq!(export_stub.started.lock().await.len(), 1);
}

#[tokio::test]
async fn persisted_export_chain_aborts_on_intervening_edit_or_cancelled_recording() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let export_stub = std::sync::Arc::new(RecordingExportStub::default());
    let state = AppState::new(storage.clone(), directory.path().to_owned())
        .with_exports(export_stub.clone());
    let project = recording_fixture(&storage).await;

    // Case 1: Intervening human edit during recording aborts automatic export.
    let job = completed_recording(&state, directory.path(), &project).await;
    let now = Utc::now();
    storage
        .put_pending_export_chain(vibe_cs_domain::PendingExportChain {
            recording_job_id: job.id,
            project_id: project.id,
            base_revision: project.revision,
            encoder: "auto".to_owned(),
            quality: 80,
            range_start_seconds: None,
            range_end_seconds: None,
            status: PendingExportChainStatus::WaitingForRecording,
            export_job_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();
    storage
        .apply_project_patch(
            ProjectPatch {
                project_id: project.id,
                base_revision: project.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Human edit mid-recording".to_owned(),
                operations: vec![ProjectEditOperation::RenameProject {
                    name: "Edited mid-recording".to_owned(),
                }],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .unwrap();
    observe_recording(state.clone(), job.id).await;
    wait_for_owner(&state, job.id).await;
    assert_eq!(export_stub.started.lock().await.len(), 0);
    let aborted = storage
        .get_pending_export_chain(job.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(aborted.status, PendingExportChainStatus::Failed);
    assert!(aborted.export_job_id.is_none());

    // Case 2: Cancelled recording marks persisted chain Cancelled.
    let project2 = recording_fixture(&storage).await;
    let mut cancelled_job = completed_recording(&state, directory.path(), &project2).await;
    cancelled_job.status = JobStatus::Cancelled;
    cancelled_job.outputs.clear();
    storage
        .put_recording_job(cancelled_job.clone())
        .await
        .unwrap();
    storage
        .put_pending_export_chain(vibe_cs_domain::PendingExportChain {
            recording_job_id: cancelled_job.id,
            project_id: project2.id,
            base_revision: project2.revision,
            encoder: "auto".to_owned(),
            quality: 80,
            range_start_seconds: None,
            range_end_seconds: None,
            status: PendingExportChainStatus::WaitingForRecording,
            export_job_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();
    state.recover_recording_materializations().await.unwrap();
    wait_for_owner(&state, cancelled_job.id).await;
    assert_eq!(export_stub.started.lock().await.len(), 0);
    let cancelled = storage
        .get_pending_export_chain(cancelled_job.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.status, PendingExportChainStatus::Cancelled);
}
