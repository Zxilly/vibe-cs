use serde_json::json;
use std::time::Duration;

use async_trait::async_trait;

use super::*;

#[derive(Debug)]
struct SuccessfulPlaybackCleanup;

#[async_trait]
impl IntegrationPort for SuccessfulPlaybackCleanup {
    async fn request(
        &self,
        capability: &str,
        _request: serde_json::Value,
    ) -> Result<serde_json::Value, vibe_cs_domain::DomainError> {
        assert_eq!(capability, "demo_stop");
        Ok(json!({ "stopped": true }))
    }
}

#[tokio::test]
async fn gsi_token_is_persistent_and_not_exposed_by_debug() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let first = AppState::new(
        vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage"),
        directory.path().to_path_buf(),
    );
    let token = first.gsi_token().to_owned();
    let rendered = format!("{first:?}");
    assert!(!rendered.contains(&token));

    let second = AppState::new(
        vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage"),
        directory.path().to_path_buf(),
    );
    assert_eq!(second.gsi_token(), token);
}

#[tokio::test]
async fn runtime_session_reservations_are_atomic_and_token_scoped() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let state = AppState::new(
        vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage"),
        directory.path().to_path_buf(),
    )
    .with_integrations(Arc::new(SuccessfulPlaybackCleanup));
    let first = state
        .reserve_playback_session()
        .await
        .expect("first playback reservation");
    let first_token = first.token;
    assert!(
        state
            .reserve_recording_session(Uuid::new_v4(), false)
            .await
            .is_err()
    );

    {
        let mut session = state.runtime_session.lock().await;
        *session = RuntimeSessionState::Idle;
    }
    let second = state
        .reserve_playback_session()
        .await
        .expect("second playback reservation");
    let second_token = second.token;
    assert_ne!(first_token, second_token);
    drop(first);
    tokio::task::yield_now().await;
    assert!(matches!(
        *state.runtime_session.lock().await,
        RuntimeSessionState::PlaybackLaunching { token } if token == second_token
    ));

    drop(second);
    for _ in 0..20 {
        if matches!(
            *state.runtime_session.lock().await,
            RuntimeSessionState::Idle
        ) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("dropping the current playback token did not release the session");
}
