use std::{sync::Arc, time::Duration};

use serde_json::json;
use uuid::Uuid;
use vibe_cs_application::IntegrationPort;
use vibe_cs_domain::DomainError;
use vibe_cs_storage::Storage;

use super::{
    assert_tracked_playback_is_running, assert_tracked_playback_is_stopped,
    spawn_exiting_playback_test_child, spawn_running_playback_test_child,
};
use crate::integration::{
    RuntimeIntegrationPort,
    playback_tracking::{TrackedPlaybackLaunch, TrackedPlaybackState, TrackedPlaybackStop},
};

#[tokio::test]
async fn playback_stop_is_idempotent_while_no_process_is_tracked() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, directory.path().to_path_buf());

    let stopped = port
        .request("demo_stop", json!({ "session_token": Uuid::new_v4() }))
        .await
        .expect("idle stop is idempotent");

    assert_eq!(stopped["stopped"], true);
    assert!(stopped["process_id"].is_null());
    assert_eq!(stopped["already_stopped"], true);
    assert_eq!(stopped["forced_process_stop"], false);
    assert!(matches!(
        *port
            .tracked_playback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        TrackedPlaybackState::Idle
    ));
}

#[tokio::test]
async fn playback_stop_rejects_a_stale_session_token_without_signalling_the_process() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let child = spawn_running_playback_test_child();
    let expected_process_id = child.id().expect("test child process identifier");
    let (process_id, cancelled) =
        TrackedPlaybackLaunch::reserve(Arc::clone(&port.tracked_playback), token)
            .expect("reserve tracked launch")
            .activate(child)
            .expect("activate tracked launch");
    assert_eq!(process_id, expected_process_id);
    assert!(!cancelled);

    let error = port
        .request("demo_stop", json!({ "session_token": Uuid::new_v4() }))
        .await
        .expect_err("stale token must be rejected");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert_tracked_playback_is_running(&port, token, process_id);
    let cleanup = port
        .request("demo_stop", json!({ "session_token": token }))
        .await
        .expect("clean up tracked test child");
    assert_eq!(cleanup["forced_process_stop"], true);
}

#[tokio::test]
async fn playback_stop_terminates_the_exact_tracked_child_and_is_retryable() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let child = spawn_running_playback_test_child();
    let expected_process_id = child.id().expect("test child process identifier");
    let (process_id, cancelled) =
        TrackedPlaybackLaunch::reserve(Arc::clone(&port.tracked_playback), token)
            .expect("reserve tracked launch")
            .activate(child)
            .expect("activate tracked launch");
    assert_eq!(process_id, expected_process_id);
    assert!(!cancelled);

    let stopped = port
        .request("demo_stop", json!({ "session_token": token }))
        .await
        .expect("stop exact tracked child");
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["process_id"], process_id);
    assert_eq!(stopped["already_stopped"], false);
    assert_eq!(stopped["forced_process_stop"], true);
    assert_tracked_playback_is_stopped(&port, token, process_id);

    let retry = port
        .request("demo_stop", json!({ "session_token": token }))
        .await
        .expect("same-token stop retry is idempotent");
    assert_eq!(retry["stopped"], true);
    assert_eq!(retry["process_id"], process_id);
    assert_eq!(retry["already_stopped"], true);
    assert_eq!(retry["forced_process_stop"], false);
    assert_tracked_playback_is_stopped(&port, token, process_id);
}

#[tokio::test]
async fn playback_stop_observes_an_exited_child_before_attempting_termination() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let child = spawn_exiting_playback_test_child();
    let expected_process_id = child.id().expect("test child process identifier");
    let (process_id, cancelled) =
        TrackedPlaybackLaunch::reserve(Arc::clone(&port.tracked_playback), token)
            .expect("reserve tracked launch")
            .activate(child)
            .expect("activate tracked launch");
    assert_eq!(process_id, expected_process_id);
    assert!(!cancelled);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let exited = {
                let mut tracked = port
                    .tracked_playback
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match &mut *tracked {
                    TrackedPlaybackState::Active { child, .. } => child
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
        .request("demo_stop", json!({ "session_token": token }))
        .await
        .expect("exited child is already stopped");

    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["process_id"], process_id);
    assert_eq!(stopped["already_stopped"], true);
    assert_eq!(stopped["forced_process_stop"], false);
    assert_tracked_playback_is_stopped(&port, token, process_id);
}

#[tokio::test]
async fn playback_stop_cancels_and_waits_for_a_pre_spawn_launch_transaction() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let launch = TrackedPlaybackLaunch::reserve(Arc::clone(&port.tracked_playback), token)
        .expect("reserve tracked launch");
    let signal = Arc::clone(&launch.signal);
    let stop_port = port.clone();
    let stop_task = tokio::spawn(async move {
        stop_port
            .request("demo_stop", json!({ "session_token": token }))
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if signal.is_cancelled() && signal.completion.receiver_count() > 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stop waits for launch cancellation");

    drop(launch);
    let stopped = stop_task
        .await
        .expect("stop task")
        .expect("cancelled launch is idempotently stopped");
    assert_eq!(stopped["stopped"], true);
    assert!(stopped["process_id"].is_null());
    assert_eq!(stopped["already_stopped"], true);
    assert_eq!(stopped["forced_process_stop"], false);
    assert!(matches!(
        *port
            .tracked_playback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        TrackedPlaybackState::Idle
    ));
}

#[tokio::test]
async fn playback_launch_rechecks_cancellation_while_activating_the_child() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let launch = TrackedPlaybackLaunch::reserve(Arc::clone(&port.tracked_playback), token)
        .expect("reserve tracked launch");
    launch.signal.cancel();
    let child = spawn_running_playback_test_child();
    let (process_id, cancelled) = launch.activate(child).expect("activate cancelled launch");
    assert!(cancelled);
    assert_tracked_playback_is_running(&port, token, process_id);

    let stopped = port
        .request("demo_stop", json!({ "session_token": token }))
        .await
        .expect("cancelled post-spawn launch is stopped");
    assert_eq!(stopped["process_id"], process_id);
    assert_eq!(stopped["forced_process_stop"], true);
    assert_tracked_playback_is_stopped(&port, token, process_id);
}

#[tokio::test]
async fn playback_stop_retry_waits_for_an_in_progress_stop_and_recovers_after_abort() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, directory.path().to_path_buf());
    let token = Uuid::new_v4();
    let child = spawn_running_playback_test_child();
    let (process_id, cancelled) =
        TrackedPlaybackLaunch::reserve(Arc::clone(&port.tracked_playback), token)
            .expect("reserve tracked launch")
            .activate(child)
            .expect("activate tracked launch");
    assert!(!cancelled);
    let stop = TrackedPlaybackStop::begin(Arc::clone(&port.tracked_playback), token)
        .expect("begin tracked stop");
    let signal = Arc::clone(&stop.signal);
    let retry_port = port.clone();
    let retry = tokio::spawn(async move {
        retry_port
            .request("demo_stop", json!({ "session_token": token }))
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if signal.completion.receiver_count() > 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("retry waits on stop transaction");

    drop(stop);
    let stopped = tokio::time::timeout(Duration::from_secs(5), retry)
        .await
        .expect("retry completes")
        .expect("retry task")
        .expect("retry safely stops restored child");
    assert_eq!(stopped["process_id"], process_id);
    assert_eq!(stopped["already_stopped"], false);
    assert_eq!(stopped["forced_process_stop"], true);
    assert_tracked_playback_is_stopped(&port, token, process_id);
}
