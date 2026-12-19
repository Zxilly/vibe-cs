use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_application::RecordingPort;
use vibe_cs_domain::{AppConfig, DomainError, JobStatus, RecordedClip};

use crate::recording_progress::RecordingProgressSink;

use super::{
    super::{
        ActiveRecording, PreparedRecording, RecordingBackend, RecordingCancellation, RecordingRun,
        RuntimeRecordingPort, demo_guard::recording_demo_hash_passes,
    },
    fixtures::{fixture, wait_for_terminal},
    startup_fakes::FailingLifecycleBackend,
};

#[tokio::test]
async fn recording_refuses_a_demo_that_changed_after_analysis() {
    let (root, _storage, port, job) = fixture(false).await;
    tokio::fs::write(root.path().join("fixture.dem"), b"changed demo")
        .await
        .expect("replace demo fixture");

    let error = port
        .execute(job)
        .await
        .expect_err("stale parser identity must not drive another Demo");
    assert!(matches!(error, DomainError::Conflict(_)));
    assert!(error.to_string().contains("fingerprint"));
}

#[tokio::test]
async fn one_job_hashes_each_unique_demo_only_once() {
    let (root, storage, port, mut job) = fixture(true).await;
    job.items.push(job.items[0].clone());
    let demo_path =
        std::path::absolute(root.path().join("fixture.dem")).expect("absolute Demo fixture path");
    recording_demo_hash_passes()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&demo_path);

    let started = port.execute(job).await.expect("start recording");
    assert_eq!(
        recording_demo_hash_passes()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&demo_path),
        Some(&1),
    );
    let cancelling = port.cancel(started).await.expect("cancel recording");
    assert_eq!(
        wait_for_terminal(&storage, cancelling.id).await.status,
        JobStatus::Cancelled
    );
}

#[tokio::test]
async fn recording_refuses_a_demo_without_a_valid_content_hash() {
    let (_root, storage, port, job) = fixture(false).await;
    let mut demo = storage
        .get_demo(job.items[0].demo_id)
        .await
        .expect("read Demo")
        .expect("Demo fixture");
    demo.content_sha256 = Some("not-a-sha256".to_owned());
    storage.put_demo(demo).await.expect("update Demo");

    let error = port
        .execute(job)
        .await
        .expect_err("an invalid content hash must fail closed");
    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("reimported"));
}

#[tokio::test]
async fn recording_refuses_a_demo_without_any_content_hash() {
    let (_root, storage, port, job) = fixture(false).await;
    let mut demo = storage
        .get_demo(job.items[0].demo_id)
        .await
        .expect("read Demo")
        .expect("Demo fixture");
    demo.content_sha256 = None;
    storage.put_demo(demo).await.expect("update Demo");

    let error = port
        .execute(job)
        .await
        .expect_err("a missing content hash must fail closed");
    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("reimported"));
}

#[cfg(windows)]
#[tokio::test]
async fn recording_holds_the_verified_demo_read_only_for_the_whole_job() {
    let (root, storage, port, job) = fixture(true).await;
    let demo_path = root.path().join("fixture.dem");
    let started = port.execute(job).await.expect("start recording");

    let write_error = std::fs::OpenOptions::new()
        .write(true)
        .open(&demo_path)
        .expect_err("a running recording must deny new Demo writers");
    assert_eq!(
        write_error.raw_os_error(),
        Some(32),
        "the verified Demo handle should reject Windows write sharing"
    );

    let cancelling = port.cancel(started).await.expect("cancel recording");
    let cancelled = wait_for_terminal(&storage, cancelling.id).await;
    assert_eq!(cancelled.status, JobStatus::Cancelled);
    for _ in 0..100 {
        match std::fs::OpenOptions::new().write(true).open(&demo_path) {
            Ok(_) => return,
            Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }
    panic!("the Demo guard should be released when the job becomes terminal");
}

#[tokio::test]
async fn fake_backend_transitions_through_cancelling_to_cancelled() {
    let (_root, storage, port, job) = fixture(true).await;
    let started = port.execute(job).await.expect("start");
    let cancelling = port.cancel(started).await.expect("cancel");
    assert_eq!(cancelling.status, JobStatus::Cancelling);
    let cancelled = wait_for_terminal(&storage, cancelling.id).await;
    assert_eq!(cancelled.status, JobStatus::Cancelled);
    assert_eq!(cancelled.outputs, [] as [vibe_cs_domain::RecordedClip; 0]);
}

#[tokio::test]
async fn cancellation_with_failed_managed_clip_cleanup_is_failed_not_cancelled() {
    let (external, _external_storage, _external_port, _external_job) = fixture(false).await;
    let victim = external.path().join("external-victim.mp4");
    let (_root, storage, _port, job) = fixture(false).await;
    let port = RuntimeRecordingPort::new(
        storage.clone(),
        Arc::new(UncleanableCancelledClipBackend {
            output_path: victim.clone(),
        }),
    );

    let started = port.execute(job).await.expect("start recording");
    let terminal = wait_for_terminal(&storage, started.id).await;

    assert_eq!(terminal.status, JobStatus::Failed);
    assert!(terminal.message.contains("cleanup"));
    assert_eq!(
        tokio::fs::read(&victim)
            .await
            .expect("external victim survives"),
        b"must-not-be-deleted"
    );
}

#[tokio::test]
async fn job_resources_are_finished_after_a_recording_failure() {
    let (_root, storage, port, mut job) = fixture(false).await;
    let config = AppConfig::default();
    let prepared = port.prepare(&job, &config).await.expect("prepared job");
    let backend = Arc::new(FailingLifecycleBackend {
        begins: AtomicUsize::new(0),
        finishes: AtomicUsize::new(0),
    });
    let cancellation = RecordingCancellation::default();
    let persistence = Arc::new(Mutex::new(()));
    let active = Arc::new(Mutex::new(HashMap::from([(
        job.id,
        ActiveRecording {
            cancellation: cancellation.clone(),
            persistence: Arc::clone(&persistence),
        },
    )])));
    backend
        .begin_job(&config, &prepared.backend_items())
        .await
        .expect("begin recording lifecycle");
    job.status = JobStatus::Running;
    storage.put_recording_job(job.clone()).await.expect("job");
    RuntimeRecordingPort::run_job(RecordingRun {
        storage: storage.clone(),
        backend: backend.clone(),
        active,
        config: AppConfig::default(),
        job: job.clone(),
        prepared,
        cancellation,
        persistence,
    })
    .await;
    assert_eq!(backend.begins.load(Ordering::SeqCst), 1);
    assert_eq!(backend.finishes.load(Ordering::SeqCst), 1);
    assert_eq!(
        storage
            .get_recording_job(job.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        JobStatus::Failed
    );
}

#[derive(Debug)]
struct UncleanableCancelledClipBackend {
    output_path: PathBuf,
}

#[async_trait]
impl RecordingBackend for UncleanableCancelledClipBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        tokio::fs::write(&self.output_path, b"must-not-be-deleted")
            .await
            .expect("external clip fixture");
        cancellation.cancel();
        Ok(RecordedClip {
            id: Uuid::new_v4(),
            path: self.output_path.to_string_lossy().into_owned(),
            title: item.request.title.clone(),
            duration_seconds: 1.0,
            demo_id: Some(item.demo.id),
            player_name: Some(item.request.player_id.clone()),
            category: "highlight".to_owned(),
            tags: Vec::new(),
            metadata: json!({
                "request_id": item.request.id,
                "capture_backend": "managed_hlae_windows_mf"
            }),
            created_at: Utc::now(),
        })
    }
}
