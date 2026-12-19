use std::time::Duration;

use uuid::Uuid;
use vibe_cs_application::IntegrationPort;
use vibe_cs_domain::DomainError;
use vibe_cs_storage::Storage;

use super::{
    assert_tracked_playback_is_running, assert_tracked_playback_is_stopped,
    spawn_exiting_playback_test_child, spawn_running_playback_test_child, test_port,
};
use crate::integration::playback_tracking::{ActivePlayback, TrackedPlaybackState};

#[tokio::test]
async fn playback_stop_is_idempotent_while_no_process_is_tracked() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = test_port(storage, directory.path().to_path_buf());

    let stopped = port
        .stop_demo(Uuid::new_v4())
        .await
        .expect("idle stop is idempotent");

    assert!(stopped.stopped);
    assert!(stopped.process_id.is_none());
    assert!(stopped.already_stopped);
    assert!(!stopped.forced_process_stop);
    assert!(matches!(
        *port.tracked_playback.lock().await,
        TrackedPlaybackState::Idle
    ));
}

#[tokio::test]
async fn playback_stop_rejects_a_stale_session_token_without_signalling_the_process() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = test_port(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let child = spawn_running_playback_test_child();
    let process_id = child.id().expect("test child process identifier");
    *port.tracked_playback.lock().await = TrackedPlaybackState::Active(Box::new(ActivePlayback {
        token,
        process_id,
        child,
        isolated_root: None,
    }));

    let error = port
        .stop_demo(Uuid::new_v4())
        .await
        .expect_err("stale token must be rejected");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert_tracked_playback_is_running(&port, token, process_id).await;
    let cleanup = port
        .stop_demo(token)
        .await
        .expect("clean up tracked test child");
    assert!(cleanup.forced_process_stop);
}

#[tokio::test]
async fn playback_stop_terminates_the_exact_tracked_child_and_is_retryable() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = test_port(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let child = spawn_running_playback_test_child();
    let process_id = child.id().expect("test child process identifier");
    *port.tracked_playback.lock().await = TrackedPlaybackState::Active(Box::new(ActivePlayback {
        token,
        process_id,
        child,
        isolated_root: None,
    }));

    let stopped = port
        .stop_demo(token)
        .await
        .expect("stop exact tracked child");
    assert!(stopped.stopped);
    assert_eq!(stopped.process_id, Some(process_id));
    assert!(!stopped.already_stopped);
    assert!(stopped.forced_process_stop);
    assert_tracked_playback_is_stopped(&port, token, process_id).await;

    let retry = port
        .stop_demo(token)
        .await
        .expect("same-token stop retry is idempotent");
    assert!(retry.stopped);
    assert_eq!(retry.process_id, Some(process_id));
    assert!(retry.already_stopped);
    assert!(!retry.forced_process_stop);
    assert_tracked_playback_is_stopped(&port, token, process_id).await;
}

#[tokio::test]
async fn playback_stop_observes_an_exited_child_before_attempting_termination() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = test_port(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let child = spawn_exiting_playback_test_child();
    let process_id = child.id().expect("test child process identifier");
    *port.tracked_playback.lock().await = TrackedPlaybackState::Active(Box::new(ActivePlayback {
        token,
        process_id,
        child,
        isolated_root: None,
    }));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let exited = {
                let mut tracked = port.tracked_playback.lock().await;
                match &mut *tracked {
                    TrackedPlaybackState::Active(active) => active
                        .child
                        .try_wait()
                        .expect("inspect exiting test child")
                        .is_some(),
                    state => panic!("expected active playback, got {state:?}"),
                }
            };
            if exited {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("test child exits");

    let stopped = port
        .stop_demo(token)
        .await
        .expect("exited child is already stopped");

    assert!(stopped.stopped);
    assert_eq!(stopped.process_id, Some(process_id));
    assert!(stopped.already_stopped);
    assert!(!stopped.forced_process_stop);
    assert_tracked_playback_is_stopped(&port, token, process_id).await;
}
