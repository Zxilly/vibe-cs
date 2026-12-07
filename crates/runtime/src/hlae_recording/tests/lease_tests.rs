use std::{path::Path, sync::Arc};

use async_trait::async_trait;
use sha2::Digest as _;
use vibe_cs_domain::{AppConfig, DomainError};

use crate::{
    OrphanedRecordingRecovery, RecordingBackend, RecordingCancellation, RecordingProgressSink,
    RuntimeHlaeSessionError, RuntimeHlaeSessionRequest,
};

use super::super::backend::HlaeRecordingBackend;
use super::super::lease::{ManagedHlaeArtifactLeaseDocument, ManagedHlaeArtifactLeaseState};
use super::super::runner::{HlaeRecordingSessionResult, HlaeSessionRunner};
use super::support::{
    FakeLaunchEnvironment, FakeSessionRunner, fixture, ignored_progress, orphaned_recording_job,
};

#[derive(Debug, Default)]
struct CancellationAfterPublishRunner {
    published: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl HlaeSessionRunner for CancellationAfterPublishRunner {
    async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
        _progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        std::fs::write(&request.output_mp4, b"verified-native-mp4").expect("fake native output");
        self.published.notify_one();
        request.cancellation.cancelled().await;
        Ok(HlaeRecordingSessionResult {
            output_path: request.output_mp4,
            output_bytes: 19,
            frame_count: 300,
            duration_100ns: 50_000_000,
            manifest_path: request
                .managed_job_root
                .join("vibe_cs_session_manifest.json"),
            loader_process_id: 100,
            game_process_id: 200,
            observed_start_tick: 1_001,
            observed_end_tick: 1_321,
            observer_steam_id64: Some(76_561_197_960_690_195),
            observer_mode_raw: Some(2),
            observer_verified_before_capture_tick: Some(1_000),
            observer_verified_at_capture_stop_tick: Some(1_321),
            audio_stream_included: true,
        })
    }
}

#[derive(Debug, Default)]
struct CancellationIgnoringRunner {
    published: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl HlaeSessionRunner for CancellationIgnoringRunner {
    async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
        _progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        std::fs::write(&request.output_mp4, b"unpublished-native-mp4").expect("fake native output");
        self.published.notify_one();
        futures_util::future::pending().await
    }
}

#[tokio::test]
async fn published_native_clip_keeps_its_exact_lease_until_database_commit() {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );

    let clip = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect("verified native clip");

    assert!(Path::new(&clip.path).is_file());
    assert!(
        directory
            .path()
            .join(format!("hlae-leases/{}.json", item.job_id))
            .is_file(),
        "publication must remain leased until RecordedClip is durable"
    );
    let lease_path = directory
        .path()
        .join(format!("hlae-leases/{}.json", item.job_id));
    let lease: ManagedHlaeArtifactLeaseDocument =
        serde_json::from_slice(&std::fs::read(lease_path).expect("published lease bytes"))
            .expect("published lease document");
    let lease_json = serde_json::to_value(&lease).expect("current lease JSON");
    let mut invalid_lease = lease_json;
    invalid_lease
        .as_object_mut()
        .expect("lease object")
        .insert("unexpected".to_owned(), serde_json::json!(true));
    assert!(serde_json::from_value::<ManagedHlaeArtifactLeaseDocument>(invalid_lease).is_err());
    assert_eq!(
        lease.state,
        ManagedHlaeArtifactLeaseState::PublishedAwaitingCommit
    );
    assert_eq!(lease.recorded_clip.as_ref(), Some(&clip));
    assert_eq!(lease.final_output_bytes, Some(19));
    assert_eq!(
        lease.final_output_sha256,
        Some(hex::encode(sha2::Sha256::digest(b"verified-native-mp4")))
    );

    let recovery = backend
        .recover_orphaned_job(&orphaned_recording_job(&item))
        .await
        .expect("recover exact verified publication");
    assert_eq!(
        recovery,
        OrphanedRecordingRecovery::PublishedClip {
            item_index: item.item_index,
            clip: Box::new(clip.clone()),
        }
    );
    assert!(
        directory
            .path()
            .join(format!("hlae-leases/{}.json", item.job_id))
            .is_file(),
        "recovery must retain evidence until storage commit"
    );

    backend
        .commit_recorded_clip(item.job_id, item.item_index, &clip)
        .await
        .expect("retire exact lease after durable storage commit");
    assert!(
        !directory
            .path()
            .join(format!("hlae-leases/{}.json", item.job_id))
            .exists()
    );
    assert!(Path::new(&clip.path).is_file());
}

#[tokio::test]
async fn published_clip_recovery_rejects_changed_final_and_retains_exact_evidence() {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let clip = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect("verified native clip");
    std::fs::write(&clip.path, b"changed-after-publication").expect("tamper final output");

    let error = backend
        .recover_orphaned_job(&orphaned_recording_job(&item))
        .await
        .expect_err("changed publication must fail closed");

    assert!(matches!(error, DomainError::CleanupFailed(_)));
    assert!(
        error
            .to_string()
            .contains("HLAE_PUBLISHED_CLIP_RECOVERY_FAILED")
    );
    assert!(Path::new(&clip.path).is_file());
    assert!(
        directory
            .path()
            .join(format!("hlae-leases/{}.json", item.job_id))
            .is_file()
    );
}

#[tokio::test]
async fn storage_commit_rejects_same_length_output_mutation_and_retains_exact_lease() {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let clip = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect("verified native clip");
    assert_eq!(b"tampered-native-mp4".len(), b"verified-native-mp4".len());
    std::fs::write(&clip.path, b"tampered-native-mp4").expect("same-length final mutation");

    let error = backend
        .commit_recorded_clip(item.job_id, item.item_index, &clip)
        .await
        .expect_err("same-length mutation must not retire publication evidence");

    assert!(matches!(error, DomainError::CleanupFailed(_)));
    assert!(
        error
            .to_string()
            .contains("HLAE_PUBLISHED_CLIP_COMMIT_FAILED")
    );
    assert!(
        directory
            .path()
            .join(format!("hlae-leases/{}.json", item.job_id))
            .is_file()
    );
    assert_eq!(
        std::fs::read(&clip.path).expect("mutated final remains for diagnosis"),
        b"tampered-native-mp4"
    );
}

#[tokio::test]
async fn cancellation_after_native_publish_removes_the_unpublished_mp4() {
    let (directory, item) = fixture();
    let runner = Arc::new(CancellationAfterPublishRunner::default());
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        runner.clone(),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let cancellation = RecordingCancellation::default();
    let config = AppConfig::default();
    let progress = ignored_progress();
    let running = backend.record_for_test(&config, &item, &cancellation, &progress);
    tokio::pin!(running);

    tokio::select! {
        () = runner.published.notified() => {}
        result = &mut running => panic!("recording finished before cancellation: {result:?}"),
    }
    cancellation.cancel();
    let error = running
        .await
        .expect_err("cancelled output must never become a recorded clip");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert!(!directory.path().join("recordings/fallen-r20.mp4").exists());
}

#[tokio::test]
async fn cancellation_drops_an_uncooperative_runner_after_a_bounded_grace() {
    let (directory, item) = fixture();
    let runner = Arc::new(CancellationIgnoringRunner::default());
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        runner.clone(),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    )
    .with_cancellation_grace(std::time::Duration::from_millis(10));
    let cancellation = RecordingCancellation::default();
    let config = AppConfig::default();
    let progress = ignored_progress();
    let running = backend.record_for_test(&config, &item, &cancellation, &progress);
    tokio::pin!(running);

    tokio::select! {
        () = runner.published.notified() => {}
        result = &mut running => panic!("recording finished before cancellation: {result:?}"),
    }
    let cancelled_at = tokio::time::Instant::now();
    cancellation.cancel();
    let error = tokio::time::timeout(std::time::Duration::from_secs(1), running)
        .await
        .expect("backend cancellation must settle inside its bounded runner grace")
        .expect_err("uncooperative runner cannot publish a clip");

    assert!(matches!(error, DomainError::CleanupFailed(_)));
    assert!(error.to_string().contains("session runner"));
    assert!(cancelled_at.elapsed() < std::time::Duration::from_secs(1));
    assert!(!directory.path().join("recordings/fallen-r20.mp4").exists());
    assert!(
        !directory
            .path()
            .join(format!("hlae-leases/{}.json", item.job_id))
            .exists(),
        "completed timeout cleanup must retire the exact lease"
    );
}
