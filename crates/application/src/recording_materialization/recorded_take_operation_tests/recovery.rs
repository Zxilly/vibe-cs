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
