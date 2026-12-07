use std::{
    sync::{
        Arc, Mutex as TestMutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use uuid::Uuid;
use vibe_cs_application::RecordingPort;
use vibe_cs_domain::{DomainError, JobStatus};

use super::{
    super::{RecordingBackend, RuntimeRecordingPort},
    fixtures::{file_backed_fixture, fixture, wait_for_terminal},
    startup_fakes::{
        BeginFailingBackend, BlockingBeginFailureBackend, BlockingRunningPersistenceBackend,
        BlockingStartupBackend, FailRunningPersistenceBackend, FailingLifecycleBackend,
    },
};

#[tokio::test]
async fn duplicate_recording_retry_is_rejected_before_backend_start() {
    let (_root, storage, _fixture_port, mut template) = fixture(false).await;
    template.items[0].id = Some(Uuid::new_v4());
    template.status = JobStatus::Failed;
    template.message = "capture interrupted".to_owned();
    let parent_id = template.id;
    storage
        .put_recording_job(template.clone())
        .await
        .expect("parent job");

    let mut first_child = template.clone();
    first_child.id = Uuid::new_v4();
    first_child.retry_of = Some(parent_id);
    storage
        .put_recording_job(first_child)
        .await
        .expect("first retry child");

    let mut duplicate = template;
    duplicate.id = Uuid::new_v4();
    duplicate.retry_of = Some(parent_id);
    duplicate.status = JobStatus::Queued;
    duplicate.message = "Queued retry".to_owned();
    let backend = Arc::new(FailingLifecycleBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
    });
    let port =
        RuntimeRecordingPort::new(storage, Arc::clone(&backend) as Arc<dyn RecordingBackend>);

    let error = port.execute(duplicate).await.expect_err("duplicate retry");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert_eq!(backend.begins.load(Ordering::SeqCst), 0);
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn accepted_retry_that_cannot_begin_is_durably_terminal() {
    let (_root, storage, _fixture_port, mut parent) = fixture(false).await;
    parent.items[0].id = Some(Uuid::new_v4());
    parent.status = JobStatus::Failed;
    parent.message = "capture interrupted".to_owned();
    let parent_snapshot = parent.clone();
    storage
        .put_recording_job(parent.clone())
        .await
        .expect("parent job");

    let mut retry = parent;
    retry.id = Uuid::new_v4();
    retry.retry_of = Some(parent_snapshot.id);
    retry.status = JobStatus::Queued;
    retry.message = "Queued retry".to_owned();
    retry.outputs.clear();
    retry.current_index = 0;
    retry.progress = 0.0;
    let backend = Arc::new(BeginFailingBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
    });
    let port = RuntimeRecordingPort::new(
        storage.clone(),
        Arc::clone(&backend) as Arc<dyn RecordingBackend>,
    );

    let failed = port
        .execute(retry.clone())
        .await
        .expect("accepted retry has a durable terminal result");

    assert_eq!(failed.id, retry.id);
    assert_eq!(failed.retry_of, Some(parent_snapshot.id));
    assert_eq!(failed.status, JobStatus::Failed);
    assert!(failed.message.contains("injected begin failure"));
    assert_eq!(
        storage
            .get_recording_job(retry.id)
            .await
            .expect("retry lookup"),
        Some(failed)
    );
    assert_eq!(
        storage
            .get_recording_job(parent_snapshot.id)
            .await
            .expect("parent lookup"),
        Some(parent_snapshot)
    );
    assert_eq!(backend.begins.load(Ordering::SeqCst), 1);
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
}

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

#[tokio::test]
async fn aborting_a_claimed_retry_start_terminalizes_its_durable_child() {
    let (_root, storage, _port, mut parent) = fixture(false).await;
    parent.status = JobStatus::Failed;
    parent.message = "capture interrupted".to_owned();
    storage
        .put_recording_job(parent.clone())
        .await
        .expect("parent job");
    let mut retry = parent.clone();
    retry.id = Uuid::new_v4();
    retry.retry_of = Some(parent.id);
    retry.status = JobStatus::Queued;
    retry.message = "Queued retry".to_owned();
    let backend = Arc::new(BlockingStartupBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());
    let executing_port = port.clone();
    let retry_id = retry.id;
    let execution = tokio::spawn(async move { executing_port.execute(retry).await });
    backend.entered.notified().await;

    execution.abort();
    let _ = execution.await;
    let failed = wait_for_terminal(&storage, retry_id).await;

    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(failed.retry_of, Some(parent.id));
    assert!(failed.message.contains("startup was interrupted"));
    assert_eq!(
        storage
            .get_recording_job(parent.id)
            .await
            .expect("parent lookup"),
        Some(parent)
    );
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
    assert_eq!(port.active.lock().await.len(), 0);
}

#[tokio::test]
async fn aborting_retry_while_its_atomic_claim_is_blocked_terminalizes_a_late_commit() {
    let (root, storage, _port, mut parent) = file_backed_fixture(false).await;
    parent.status = JobStatus::Failed;
    parent.message = "capture interrupted".to_owned();
    storage
        .put_recording_job(parent.clone())
        .await
        .expect("parent job");
    let mut retry = parent.clone();
    retry.id = Uuid::new_v4();
    retry.retry_of = Some(parent.id);
    retry.status = JobStatus::Queued;
    retry.message = "Queued retry".to_owned();
    let backend = Arc::new(BlockingStartupBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());
    let database_path = storage
        .database_path()
        .await
        .expect("database path")
        .expect("file-backed fixture database");
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let connection_holder = tokio::task::spawn_blocking(move || {
        let connection = rusqlite::Connection::open(database_path)?;
        connection.execute_batch("PRAGMA foreign_keys = ON; BEGIN EXCLUSIVE;")?;
        entered_tx.send(()).expect("announce database lock");
        release_rx.recv().expect("release database lock");
        connection.execute_batch("ROLLBACK")?;
        Ok::<_, rusqlite::Error>(())
    });
    entered_rx.recv().expect("database lock entered");
    let executing_port = port.clone();
    let retry_id = retry.id;
    let execution = tokio::spawn(async move { executing_port.execute(retry).await });
    for _ in 0..100 {
        if port.active.lock().await.contains_key(&retry_id) || execution.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(port.active.lock().await.contains_key(&retry_id));

    execution.abort();
    let _ = execution.await;
    release_tx.send(()).expect("release connection holder");
    connection_holder
        .await
        .expect("connection holder task")
        .expect("connection holder");
    let failed = wait_for_terminal(&storage, retry_id).await;

    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(failed.retry_of, Some(parent.id));
    assert!(failed.message.contains("startup was interrupted"));
    assert_eq!(backend.begins.load(Ordering::SeqCst), 0);
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
    assert_eq!(port.active.lock().await.len(), 0);
    drop(root);
}

#[tokio::test]
async fn aborting_retry_after_begin_failure_keeps_the_guard_armed_through_terminalization() {
    let (_root, storage, _port, mut parent) = fixture(false).await;
    parent.status = JobStatus::Failed;
    parent.message = "capture interrupted".to_owned();
    storage
        .put_recording_job(parent.clone())
        .await
        .expect("parent job");
    let mut retry = parent.clone();
    retry.id = Uuid::new_v4();
    retry.retry_of = Some(parent.id);
    retry.status = JobStatus::Queued;
    retry.message = "Queued retry".to_owned();
    let backend = Arc::new(BlockingBeginFailureBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
        finish_entered: tokio::sync::Notify::new(),
        finish_release: tokio::sync::Notify::new(),
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());
    let executing_port = port.clone();
    let retry_id = retry.id;
    let execution = tokio::spawn(async move { executing_port.execute(retry).await });
    backend.finish_entered.notified().await;

    execution.abort();
    let _ = execution.await;
    let failed = wait_for_terminal(&storage, retry_id).await;

    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(failed.retry_of, Some(parent.id));
    assert!(failed.message.contains("startup was interrupted"));
    assert_eq!(backend.begins.load(Ordering::SeqCst), 1);
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 2);
    assert_eq!(port.active.lock().await.len(), 0);
}

#[tokio::test]
async fn accepted_retry_terminalizes_when_its_running_state_cannot_be_persisted() {
    let (_root, storage, _port, mut parent) = file_backed_fixture(false).await;
    parent.status = JobStatus::Failed;
    parent.message = "capture interrupted".to_owned();
    storage
        .put_recording_job(parent.clone())
        .await
        .expect("parent job");
    let mut retry = parent.clone();
    retry.id = Uuid::new_v4();
    retry.retry_of = Some(parent.id);
    retry.status = JobStatus::Queued;
    retry.message = "Queued retry".to_owned();
    let backend = Arc::new(FailRunningPersistenceBackend {
        database_path: storage
            .database_path()
            .await
            .expect("database path")
            .expect("file-backed fixture database"),
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());

    let failed = port
        .execute(retry)
        .await
        .expect("accepted retry returns a durable terminal state");

    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(failed.retry_of, Some(parent.id));
    assert!(
        failed.message.contains("storage operation failed"),
        "{}",
        failed.message
    );
    assert_eq!(
        storage
            .get_recording_job(failed.id)
            .await
            .expect("child lookup"),
        Some(failed)
    );
    assert_eq!(backend.begins.load(Ordering::SeqCst), 1);
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
    assert_eq!(port.active.lock().await.len(), 0);
}

#[tokio::test]
async fn cancelling_a_retry_during_backend_start_persists_a_terminal_child() {
    let (_root, storage, _port, mut parent) = fixture(false).await;
    parent.status = JobStatus::Failed;
    parent.message = "capture interrupted".to_owned();
    storage
        .put_recording_job(parent.clone())
        .await
        .expect("parent job");
    let mut retry = parent.clone();
    retry.id = Uuid::new_v4();
    retry.retry_of = Some(parent.id);
    retry.status = JobStatus::Queued;
    retry.message = "Queued retry".to_owned();
    let backend = Arc::new(BlockingStartupBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());
    let executing_port = port.clone();
    let executing_retry = retry.clone();
    let execution = tokio::spawn(async move { executing_port.execute(executing_retry).await });
    backend.entered.notified().await;
    let durable = storage
        .get_recording_job(retry.id)
        .await
        .expect("retry lookup")
        .expect("retry is claimed before backend start");

    let cancelling = port.cancel(durable).await.expect("cancel retry start");
    assert_eq!(cancelling.status, JobStatus::Cancelling);
    backend.release.notify_one();
    let cancelled = execution
        .await
        .expect("execution task")
        .expect("accepted retry returns its durable terminal state");

    assert_eq!(cancelled.status, JobStatus::Cancelled);
    assert_eq!(
        storage
            .get_recording_job(retry.id)
            .await
            .expect("retry lookup"),
        Some(cancelled.clone())
    );
    assert_eq!(
        storage
            .get_recording_job(parent.id)
            .await
            .expect("parent lookup"),
        Some(parent)
    );
    assert!(cancelled.retryable_suffix().is_ok());
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
    assert_eq!(port.active.lock().await.len(), 0);
}
