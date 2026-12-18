use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use vibe_cs_hlae::{CS2_OBSERVER_MODE_IN_EYE, HlaePlanMode};

use crate::{HlaeTakeMp4EncodeError, HlaeTakeMp4EncodeEvidence};

use super::{
    super::{
        HLAE_ENCODED_OUTPUT_FILE, HLAE_PARTIAL_OUTPUT_FILE, RUNTIME_HLAE_SESSION_MANIFEST_FILE,
        RuntimeHlaeSessionError, RuntimeHlaeSessionOrchestrator,
        artifacts::RuntimeHlaeArtifactManifest, cleanup::remove_completed_encode_output,
    },
    fakes_launcher::{
        BridgeFailureProcessLauncher, FakeProcessLauncher, FakeSteamClientReadiness,
        SteamOrderedProcessLauncher,
    },
    fakes_support::{CancellationIgnoringEncoder, FakeDiskPreflight, FakeEncoder},
    player_pov_request, request,
};

#[tokio::test]
async fn authenticated_capture_finalizes_a_stable_take_and_publishes_once() {
    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Capture);
    let output = request.output_mp4.clone();
    let job = request.managed_job_root.clone();
    let user_config_directory = request
        .launch_inputs
        .user_config_directory
        .clone()
        .expect("fixture user config");
    let source_convars =
        fs::read(user_config_directory.join("cs2_user_convars_0_slot0.vcfg")).unwrap();
    let source_autoexec = fs::read(user_config_directory.join("autoexec.cfg")).unwrap();
    let closed = Arc::new(AtomicBool::new(false));
    let encoder = Arc::new(FakeEncoder::default());
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(FakeProcessLauncher {
            closed: Arc::clone(&closed),
            loader_exit_code: None,
        }),
        encoder.clone(),
        Arc::new(FakeDiskPreflight),
    );

    let evidence = orchestrator.run(request).await.unwrap();

    assert!(closed.load(Ordering::Acquire));
    assert_eq!(evidence.loader_process_id, 41);
    assert_eq!(evidence.game_process_id, std::process::id());
    assert_eq!(evidence.mp4_summary.output_path, output);
    // The bridge observes the command after view 9, arming the first image at 10.
    assert_eq!(evidence.observed_capture_span.start_tick(), 9);
    assert_eq!(evidence.observed_capture_span.end_tick(), 13);
    assert_eq!(evidence.frame_count_bounds.minimum, 1);
    assert_eq!(evidence.frame_count_bounds.maximum, 4);
    assert_eq!(fs::read(output).unwrap(), b"verified fake MP4");
    assert!(
        !job.join(HLAE_ENCODED_OUTPUT_FILE).exists(),
        "job-local staging MP4 must be consumed by no-clobber publication"
    );
    assert!(job.join(RUNTIME_HLAE_SESSION_MANIFEST_FILE).is_file());
    assert!(job.join("vibe_cs_commands.xml").is_file());
    assert!(job.join("vibe_cs_bridge.js").is_file());
    assert!(!job.join("cfg/cs2_user_convars_0_slot0.vcfg").exists());
    assert!(!job.join("cfg/cs2_user_keys_0_slot0.vcfg").exists());
    assert!(job.join("cfg/autoexec.cfg").is_file());
    assert_eq!(
        fs::read(user_config_directory.join("cs2_user_convars_0_slot0.vcfg")).unwrap(),
        source_convars,
        "managed CS2 must never write through to the user's Steam configuration"
    );
    assert_eq!(
        fs::read(user_config_directory.join("autoexec.cfg")).unwrap(),
        source_autoexec,
        "managed startup must not replace the user's autoexec"
    );
    assert!(
        !job.join("capture").exists(),
        "verified source frames must not be retained by default"
    );
    let encode_request = encoder.request.lock().unwrap().clone().unwrap();
    assert_eq!(encode_request.minimum_frames, 1);
    assert_eq!(encode_request.maximum_frames, 4);
}

#[tokio::test]
async fn steam_client_is_ready_before_hlae_launch() {
    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Capture);
    let steam_ready = Arc::new(AtomicBool::new(false));
    let closed = Arc::new(AtomicBool::new(false));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_all_backends(
        Arc::new(SteamOrderedProcessLauncher {
            ready: Arc::clone(&steam_ready),
            closed: Arc::clone(&closed),
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
        Arc::new(FakeSteamClientReadiness {
            ready: Arc::clone(&steam_ready),
        }),
    );

    orchestrator.run(request).await.expect("managed capture");

    assert!(steam_ready.load(Ordering::Acquire));
    assert!(closed.load(Ordering::Acquire));
}

#[tokio::test]
async fn managed_capture_reports_verified_pipeline_stages_in_order() {
    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Capture);
    let closed = Arc::new(AtomicBool::new(false));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(FakeProcessLauncher {
            closed,
            loader_exit_code: None,
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
    );
    let (progress, mut updates) = crate::recording_progress::recording_progress_channel();

    let capture = orchestrator.run_with_progress(request, progress);
    let collect = async move {
        let mut stages = Vec::new();
        while let Some(stage) = updates.recv().await {
            stages.push(stage);
        }
        stages
    };
    let (result, stages) = tokio::join!(capture, collect);

    result.expect("managed capture");
    assert_eq!(
        stages,
        vec![
            crate::recording_progress::RecordingStage::Launching,
            crate::recording_progress::RecordingStage::Seeking,
            crate::recording_progress::RecordingStage::Capturing,
            crate::recording_progress::RecordingStage::Stabilizing,
            crate::recording_progress::RecordingStage::Encoding,
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn encoder_shutdown_uses_exactly_its_configured_grace_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let staged = directory.path().join("staged.mp4");
    let partial = directory.path().join("partial.mp4");
    let mut encoder = tokio::spawn(std::future::pending::<
        Result<HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeError>,
    >());
    let grace = Duration::from_millis(20);
    let started = tokio::time::Instant::now();
    let shutdown = remove_completed_encode_output(&mut encoder, grace, &staged, &partial);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(&mut shutdown).is_pending());
    tokio::time::advance(Duration::from_millis(19)).await;
    assert!(
        futures_util::poll!(&mut shutdown).is_pending(),
        "must allow the full grace period"
    );
    tokio::time::advance(Duration::from_millis(1)).await;
    let error = shutdown
        .await
        .expect_err("unfinished encoder must time out");
    assert!(
        matches!(error, RuntimeHlaeSessionError::CancellationTimedOut { timeout, .. } if timeout == grace)
    );
    assert_eq!(started.elapsed(), grace);
}

#[tokio::test]
async fn cancellation_has_a_bounded_encoder_shutdown_and_never_publishes_the_mp4() {
    let directory = tempfile::tempdir().unwrap();
    let mut request = request(&directory, HlaePlanMode::Capture);
    request.timeouts.cancellation_grace = Duration::from_millis(20);
    let cancellation = request.cancellation.clone();
    let output = request.output_mp4.clone();
    let job = request.managed_job_root.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let encoder_started = Arc::new(AtomicBool::new(false));
    let (release, wait_for_release) = std::sync::mpsc::channel();
    let encoder_finished = Arc::new(tokio::sync::Notify::new());
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(FakeProcessLauncher {
            closed: Arc::clone(&closed),
            loader_exit_code: None,
        }),
        Arc::new(CancellationIgnoringEncoder {
            started: Arc::clone(&encoder_started),
            release: Mutex::new(wait_for_release),
            finished: Arc::clone(&encoder_finished),
        }),
        Arc::new(FakeDiskPreflight),
    );
    let running = tokio::spawn(async move { orchestrator.run(request).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !encoder_started.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("fake encoder should start");

    cancellation.cancel();
    // This is an integration watchdog, not a wall-clock assertion about
    // the CI scheduler. The exact 20 ms policy is tested with virtual time.
    let error = tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .expect("cancelled session must terminate")
        .expect("orchestrator task")
        .expect_err("cancelled encode cannot publish a clip");

    assert!(matches!(
        error,
        RuntimeHlaeSessionError::CancellationTimedOut {
            phase: "finishing the native encoder",
            ..
        }
    ));
    assert!(closed.load(Ordering::Acquire));
    assert!(!output.exists(), "cancelled output must not be published");
    release
        .send(())
        .expect("release the late encoder after cleanup");
    tokio::time::timeout(Duration::from_secs(2), encoder_finished.notified())
        .await
        .expect("late encoder attempted its write");
    assert!(
        !output.exists(),
        "late encoder completion must remain isolated"
    );
    assert!(
        !job.join(HLAE_ENCODED_OUTPUT_FILE).exists(),
        "late encoder completion must not retain a staged MP4"
    );
    assert!(
        !job.join(HLAE_PARTIAL_OUTPUT_FILE).exists(),
        "late encoder completion must not retain a partial MP4"
    );
}

#[tokio::test]
async fn timeout_policy_rejects_an_unbounded_cancellation_grace_before_claiming_the_job() {
    for cancellation_grace in [Duration::ZERO, Duration::from_secs(61)] {
        let directory = tempfile::tempdir().unwrap();
        let mut request = request(&directory, HlaePlanMode::Capture);
        let job = request.managed_job_root.clone();
        request.timeouts.cancellation_grace = cancellation_grace;

        let error = RuntimeHlaeSessionOrchestrator::default()
            .run(request)
            .await
            .expect_err("cancellation grace must remain bounded");

        assert!(error.to_string().contains("bounded ranges"));
        assert!(!job.exists());
    }
}

#[tokio::test]
async fn nonzero_loader_exit_fails_immediately_and_closes_the_whole_job() {
    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Capture);
    let output = request.output_mp4.clone();
    let job = request.managed_job_root.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(FakeProcessLauncher {
            closed: Arc::clone(&closed),
            loader_exit_code: Some(7),
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
    );

    let error = orchestrator
        .run(request)
        .await
        .expect_err("a nonzero custom-loader exit must fail closed");

    assert!(matches!(
        error,
        RuntimeHlaeSessionError::LoaderExited { exit_code: 7 }
    ));
    assert!(closed.load(Ordering::Acquire));
    assert!(!job.exists());
    assert!(!output.exists());
}

#[tokio::test]
async fn authenticated_bridge_failure_keeps_its_actionable_reason() {
    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Capture);
    let closed = Arc::new(AtomicBool::new(false));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(BridgeFailureProcessLauncher {
            closed: Arc::clone(&closed),
            reason: "demo playback crossed a transient round boundary",
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
    );

    let error = orchestrator
        .run(request)
        .await
        .expect_err("authenticated bridge failure must stop capture");

    assert!(closed.load(Ordering::Acquire));
    assert!(
        error
            .to_string()
            .contains("demo playback crossed a transient round boundary")
    );
}

#[tokio::test]
async fn public_player_pov_request_is_compiled_only_after_the_job_is_claimed() {
    let directory = tempfile::tempdir().unwrap();
    let request = player_pov_request(&directory);
    let job = request.managed_job_root.clone();
    assert!(!job.exists(), "callers must not pre-create the managed job");
    let closed = Arc::new(AtomicBool::new(false));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(FakeProcessLauncher {
            closed: Arc::clone(&closed),
            loader_exit_code: None,
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
    );

    let evidence = orchestrator.run(request).await.unwrap();

    assert!(closed.load(Ordering::Acquire));
    let observer = evidence
        .observer_evidence
        .expect("player POV must retain independent observer evidence");
    assert_eq!(observer.steam_id64(), 76_561_198_000_000_001);
    assert_eq!(observer.observer_mode(), CS2_OBSERVER_MODE_IN_EYE);
    assert_eq!(observer.verified_before_capture_tick(), 10);
    assert_eq!(observer.verified_at_capture_stop_tick(), Some(13));
    let command = fs::read_to_string(job.join("vibe_cs_commands.xml")).unwrap();
    assert!(command.contains("spec_mode 2; spec_player 2"));
    assert!(!command.contains("mirv_campath load"));
    let manifest = fs::read_to_string(job.join(RUNTIME_HLAE_SESSION_MANIFEST_FILE)).unwrap();
    assert!(manifest.contains("\"captureProgram\": \"playerPov\""));
    let current: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let mut invalid = current;
    invalid
        .as_object_mut()
        .unwrap()
        .insert("unexpected".to_owned(), serde_json::json!(true));
    assert!(serde_json::from_value::<RuntimeHlaeArtifactManifest>(invalid).is_err());
    assert!(!job.join("capture").exists());
}
