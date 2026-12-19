use std::{
    sync::{
        Arc, Mutex as TestMutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use uuid::Uuid;
use vibe_cs_application::RecordingPort;
use vibe_cs_domain::JobStatus;

use super::{
    super::RuntimeRecordingPort,
    fixtures::{file_backed_fixture, fixture, wait_for_terminal},
    startup_fakes::{BlockingRunningPersistenceBackend, BlockingStartupBackend},
};

#[tokio::test]
async fn aborting_execute_during_begin_releases_the_job_context_and_active_reservation() {
    let (_root, storage, _port, job) = fixture(false).await;
    let backend = Arc::new(BlockingStartupBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());
    let first_port = port.clone();
    let first_job = job.clone();
    let first = tokio::spawn(async move { first_port.execute(first_job).await });
    backend.entered.notified().await;

    first.abort();
    let _ = first.await;
    for _ in 0..100 {
        if backend.finishes.load(Ordering::SeqCst) == 1 && port.active.lock().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
    assert_eq!(port.active.lock().await.len(), 0);

    let mut next = job;
    next.id = Uuid::new_v4();
    let started = port
        .execute(next)
        .await
        .expect("aborted startup must not block the next recording job");
    assert_eq!(started.status, JobStatus::Running);
    assert_eq!(
        wait_for_terminal(&storage, started.id).await.status,
        JobStatus::Failed
    );
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn aborting_normal_start_during_running_persistence_terminalizes_a_late_commit() {
    let (_root, storage, _port, job) = file_backed_fixture(false).await;
    let backend = Arc::new(BlockingRunningPersistenceBackend {
        database_path: storage
            .database_path()
            .await
            .expect("database path")
            .expect("file-backed fixture database"),
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
        lock_entered: tokio::sync::Notify::new(),
        database_lock: TestMutex::new(None),
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());
    let executing_port = port.clone();
    let job_id = job.id;
    let execution = tokio::spawn(async move { executing_port.execute(job).await });
    backend.lock_entered.notified().await;

    execution.abort();
    let _ = execution.await;
    let failed = wait_for_terminal(&storage, job_id).await;

    assert_eq!(failed.status, JobStatus::Failed);
    assert!(failed.message.contains("startup was interrupted"));
    assert_eq!(backend.begins.load(Ordering::SeqCst), 1);
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
    assert_eq!(port.active.lock().await.len(), 0);
}
