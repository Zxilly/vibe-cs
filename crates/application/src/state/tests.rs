use super::*;

#[tokio::test]
async fn runtime_session_reservations_are_exclusive_and_token_scoped() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let state = AppState::new(
        vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage"),
        directory.path().to_path_buf(),
    );

    let first_token = state
        .reserve_playback_session()
        .await
        .expect("first playback reservation");
    assert!(
        state
            .reserve_recording_session(Uuid::new_v4(), false)
            .await
            .is_err()
    );
    assert!(state.reserve_playback_session().await.is_err());

    // Releasing a different token does not clear the active playback session.
    state.release_playback_session(Uuid::new_v4()).await;
    assert_eq!(state.runtime_session_snapshot().await, ("playback", None));

    state.release_playback_session(first_token).await;
    assert_eq!(state.runtime_session_snapshot().await, ("idle", None));

    let job_id = Uuid::new_v4();
    assert!(
        state
            .reserve_recording_session(job_id, false)
            .await
            .expect("recording reservation")
    );
    assert_eq!(
        state.runtime_session_snapshot().await,
        ("recording", Some(job_id))
    );
    assert!(state.reserve_playback_session().await.is_err());
    state.release_recording_session(job_id).await;
    assert_eq!(state.runtime_session_snapshot().await, ("idle", None));
}
