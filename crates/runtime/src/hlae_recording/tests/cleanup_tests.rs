use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use sha2::Digest as _;
use vibe_cs_domain::{AppConfig, DomainError};

use crate::{
    RecordingBackend, RecordingCancellation, RecordingProgressSink, RuntimeHlaeCaptureProgram,
    RuntimeHlaeSessionError, RuntimeHlaeSessionRequest,
};

use super::super::backend::HlaeRecordingBackend;
use super::super::lease::{
    ManagedHlaeArtifactLeaseDocument, create_managed_hlae_artifact_lease,
    recover_managed_hlae_artifacts,
};
use super::super::runner::{HlaeRecordingSessionResult, HlaeSessionRunner};
use super::support::{
    FakeLaunchEnvironment, FakeSessionRunner, fixture, ignored_progress, orphaned_recording_job,
};

#[tokio::test]
async fn changed_demo_after_native_capture_removes_the_unpublished_mp4() {
    #[derive(Debug)]
    struct ReplacingDemoRunner;

    #[async_trait]
    impl HlaeSessionRunner for ReplacingDemoRunner {
        async fn run(
            &self,
            request: RuntimeHlaeSessionRequest,
            _progress: RecordingProgressSink,
        ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
            let demo_path = match &request.capture_program {
                RuntimeHlaeCaptureProgram::PlayerPov(plan) => plan.demo_path.clone(),
                RuntimeHlaeCaptureProgram::Camera(_) => unreachable!("player POV fixture"),
            };
            std::fs::write(&request.output_mp4, b"verified-native-mp4")
                .expect("fake native output");
            std::fs::write(demo_path, b"changed while recording")
                .expect("replace Demo during capture");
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

    let (directory, mut item) = fixture();
    item.demo.content_sha256 = Some(hex::encode(sha2::Sha256::digest(b"PBDEMS2 fixture")));
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(ReplacingDemoRunner),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let error = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect_err("changed source Demo must prevent MP4 publication");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert!(!directory.path().join("recordings/fallen-r20.mp4").exists());
}

#[tokio::test]
async fn untrusted_runner_output_path_never_publishes_or_deletes_an_external_file() {
    #[derive(Debug)]
    struct ExternalPathRunner {
        victim: PathBuf,
    }

    #[async_trait]
    impl HlaeSessionRunner for ExternalPathRunner {
        async fn run(
            &self,
            request: RuntimeHlaeSessionRequest,
            _progress: RecordingProgressSink,
        ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
            std::fs::write(&request.output_mp4, b"unpublished-native-mp4")
                .expect("fake expected output");
            Ok(HlaeRecordingSessionResult {
                output_path: self.victim.clone(),
                output_bytes: 22,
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

    let (directory, item) = fixture();
    let victim_directory = tempfile::tempdir().expect("external victim directory");
    let victim = victim_directory.path().join("do-not-delete.mp4");
    std::fs::write(&victim, b"external-user-file").expect("external victim fixture");
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(ExternalPathRunner {
            victim: victim.clone(),
        }),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );

    let error = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect_err("runner output outside the managed root must be rejected");

    assert!(matches!(error, DomainError::Internal(_)));
    assert_eq!(
        std::fs::read(&victim).expect("external victim must survive"),
        b"external-user-file"
    );
    assert!(!directory.path().join("recordings/fallen-r20.mp4").exists());
}

#[tokio::test]
async fn failed_session_removes_only_its_validated_expected_output() {
    #[derive(Debug)]
    struct FailingAfterPublishRunner;

    #[async_trait]
    impl HlaeSessionRunner for FailingAfterPublishRunner {
        async fn run(
            &self,
            request: RuntimeHlaeSessionRequest,
            _progress: RecordingProgressSink,
        ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
            std::fs::write(&request.output_mp4, b"unpublished-native-mp4")
                .expect("fake expected output");
            Err(RuntimeHlaeSessionError::Hlae(
                vibe_cs_hlae::HlaeError::InvalidPlan("fixture failure".to_owned()),
            ))
        }
    }

    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FailingAfterPublishRunner),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );

    let error = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect_err("failed sessions must not leave unpublished output");

    assert!(matches!(error, DomainError::InvalidInput(_)));
    assert!(!directory.path().join("recordings/fallen-r20.mp4").exists());
}

#[tokio::test]
async fn cleanup_failure_is_reported_together_with_the_primary_output_error() {
    #[derive(Debug)]
    struct DirectoryOutputRunner;

    #[async_trait]
    impl HlaeSessionRunner for DirectoryOutputRunner {
        async fn run(
            &self,
            request: RuntimeHlaeSessionRequest,
            _progress: RecordingProgressSink,
        ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
            std::fs::create_dir(&request.output_mp4).expect("invalid directory output");
            Ok(HlaeRecordingSessionResult {
                output_path: request.output_mp4,
                output_bytes: 0,
                frame_count: 0,
                duration_100ns: 0,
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
                audio_stream_included: false,
            })
        }
    }

    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(DirectoryOutputRunner),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );

    let error = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect_err("invalid output and failed cleanup must both be reported");

    assert!(matches!(error, DomainError::CleanupFailed(_)));
    assert!(error.to_string().contains("cleanup also failed"));
}

#[tokio::test]
async fn trusted_orphan_lease_removes_only_bound_raw_and_partial_artifacts() {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let roots = backend.ensure_managed_roots().await.expect("managed roots");
    let final_output = roots
        .expected_output(&item.segment.output_file_name)
        .expect("managed final output");
    let lease =
        create_managed_hlae_artifact_lease(&roots, item.job_id, item.item_index, &final_output)
            .expect("durable artifact lease");
    std::fs::create_dir(&lease.job_root).expect("job root");
    std::fs::create_dir(&lease.capture_root).expect("capture root");
    let take = lease.capture_root.join("take0000");
    std::fs::create_dir(&take).expect("take root");
    std::fs::write(take.join("00000.tga"), b"raw-frame").expect("raw frame");
    std::fs::write(take.join("audio.wav"), b"raw-audio").expect("raw audio");
    std::fs::write(&lease.staged_output_mp4, b"staged").expect("staged MP4");
    std::fs::write(&lease.partial_output_mp4, b"partial").expect("partial MP4");
    std::fs::write(&final_output, b"published-final").expect("final output evidence");
    let unrelated = roots.recordings.join("unrelated.mp4");
    std::fs::write(&unrelated, b"unrelated").expect("unrelated output");

    backend
        .recover_orphaned_job(&orphaned_recording_job(&item))
        .await
        .expect("trusted orphan cleanup through recording backend");

    assert!(!lease.capture_root.exists());
    assert!(!lease.staged_output_mp4.exists());
    assert!(!lease.partial_output_mp4.exists());
    assert!(!lease.lease_path.exists());
    assert_eq!(
        std::fs::read(final_output).expect("final survives"),
        b"published-final"
    );
    assert_eq!(
        std::fs::read(unrelated).expect("unrelated survives"),
        b"unrelated"
    );
}

#[tokio::test]
async fn tampered_orphan_lease_never_deletes_an_external_partial_path() {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let roots = backend.ensure_managed_roots().await.expect("managed roots");
    let final_output = roots
        .expected_output(&item.segment.output_file_name)
        .expect("managed final output");
    let lease =
        create_managed_hlae_artifact_lease(&roots, item.job_id, item.item_index, &final_output)
            .expect("durable artifact lease");
    let victim_directory = tempfile::tempdir().expect("external victim root");
    let victim = victim_directory.path().join("external.partial.mp4");
    std::fs::write(&victim, b"external-user-file").expect("external victim");
    let bytes = std::fs::read(&lease.lease_path).expect("read trusted lease");
    let mut document: ManagedHlaeArtifactLeaseDocument =
        serde_json::from_slice(&bytes).expect("decode trusted lease");
    document.partial_output_mp4 = victim.clone();
    std::fs::remove_file(&lease.lease_path).expect("replace lease fixture");
    let bytes = serde_json::to_vec(&document).expect("encode tampered lease");
    std::fs::write(&lease.lease_path, bytes).expect("tampered lease fixture");

    let error = backend
        .recover_orphaned_job(&orphaned_recording_job(&item))
        .await
        .expect_err("tampered lease must fail closed");

    assert!(matches!(error, DomainError::Internal(_)));
    assert_eq!(
        std::fs::read(&victim).expect("external victim survives"),
        b"external-user-file"
    );
    assert!(lease.lease_path.is_file(), "recovery evidence must remain");
}

#[tokio::test]
async fn orphan_recovery_without_an_exact_lease_never_scans_managed_jobs() {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let roots = backend.ensure_managed_roots().await.expect("managed roots");
    let unleased_job = roots.jobs.join("capture-unleased");
    let take = unleased_job.join("capture/take0000");
    std::fs::create_dir_all(&take).expect("unleased capture tree");
    let raw = take.join("00000.tga");
    std::fs::write(&raw, b"unleased-raw").expect("unleased raw frame");

    recover_managed_hlae_artifacts(&roots, item.job_id, Some(item.item_index), None)
        .expect("missing lease is a safe no-op");

    assert_eq!(
        std::fs::read(raw).expect("unleased artifact survives"),
        b"unleased-raw"
    );
}
