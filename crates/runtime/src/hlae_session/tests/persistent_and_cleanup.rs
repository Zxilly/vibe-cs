use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[cfg(windows)]
use std::time::Duration;

use vibe_cs_hlae::HlaePlanMode;

use crate::recording_progress::recording_progress_channel;

#[cfg(windows)]
use super::super::cleanup::cleanup_failed_session;
use super::{
    super::{RuntimeHlaeCaptureProgram, RuntimeHlaeSessionOrchestrator},
    fakes_launcher::{FakeProcessLauncher, PersistentFakeProcessLauncher},
    fakes_support::{FakeDiskPreflight, FakeEncoder},
    player_pov_request, request,
};

#[tokio::test]
async fn successful_cleanup_accepts_named_render_pass_directories() {
    let directory = tempfile::tempdir().unwrap();
    let job = directory.path().join("job-001");
    let capture = job.join("capture");
    let take = capture.join("take0000");
    fs::create_dir_all(take.join("screen")).unwrap();
    fs::create_dir_all(take.join("vibe_world")).unwrap();
    fs::write(take.join("screen/00000.tga"), b"screen").unwrap();
    fs::write(take.join("vibe_world/00000.tga"), b"world").unwrap();
    fs::write(take.join("audio.wav"), b"audio").unwrap();
    let output = directory.path().join("clip.mp4");
    fs::write(&output, b"published").unwrap();

    super::super::cleanup::remove_successful_capture_tree(&job, &take, &output)
        .expect("named render-pass streams are owned by the capture tree");

    assert!(!capture.exists());
    assert!(output.is_file());
}

#[tokio::test]
async fn persistent_pov_session_keeps_one_process_until_typed_finish() {
    let directory = tempfile::tempdir().unwrap();
    let request = player_pov_request(&directory);
    let job = request.managed_job_root.clone();
    let output = request.output_mp4.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(FakeProcessLauncher {
            closed: Arc::clone(&closed),
            loader_exit_code: None,
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
    );
    let (progress, receiver) = recording_progress_channel();
    drop(receiver);

    let (session, evidence) = orchestrator
        .begin_persistent_with_progress(request, progress)
        .await
        .expect("first persistent Take");

    assert!(!closed.load(Ordering::Acquire));
    assert_eq!(evidence.mp4_summary.output_path, output);
    assert!(output.is_file());
    assert!(job.join("capture/take0000").is_dir());
    assert!(job.join("cfg/cs2_user_convars_0_slot0.vcfg").is_file());

    orchestrator
        .finish_persistent(session)
        .await
        .expect("typed finish");

    assert!(closed.load(Ordering::Acquire));
    assert!(!job.join("capture").exists());
    assert!(!job.join("cfg/cs2_user_convars_0_slot0.vcfg").exists());
}

#[tokio::test]
async fn persistent_pov_session_records_two_takes_with_one_process() {
    let directory = tempfile::tempdir().unwrap();
    let first = player_pov_request(&directory);
    let mut second = first.clone();
    second.take_index = 1;
    second.output_mp4 = directory.path().join("clip-2.mp4");
    let RuntimeHlaeCaptureProgram::PlayerPov(plan) = &mut second.capture_program else {
        unreachable!()
    };
    plan.start_tick = 14;
    plan.end_tick = 17;
    let first_output = first.output_mp4.clone();
    let second_output = second.output_mp4.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let launches = Arc::new(AtomicUsize::new(0));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(PersistentFakeProcessLauncher {
            closed: Arc::clone(&closed),
            launches: Arc::clone(&launches),
            fail_second: false,
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
    );
    let (first_progress, first_receiver) = recording_progress_channel();
    drop(first_receiver);
    let (mut session, first_evidence) = orchestrator
        .begin_persistent_with_progress(first, first_progress)
        .await
        .expect("first Take");
    let (second_progress, second_receiver) = recording_progress_channel();
    drop(second_receiver);

    let second_evidence = orchestrator
        .capture_next_persistent_with_progress(&mut session, second, second_progress)
        .await
        .expect("second Take");

    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert!(!closed.load(Ordering::Acquire));
    assert_eq!(
        first_evidence.loader_process_id,
        second_evidence.loader_process_id
    );
    assert_eq!(
        first_evidence.game_process_id,
        second_evidence.game_process_id
    );
    assert_eq!(fs::read(&first_output).unwrap(), b"verified fake MP4");
    assert_eq!(fs::read(&second_output).unwrap(), b"verified fake MP4");

    orchestrator
        .finish_persistent(session)
        .await
        .expect("finish shared session");

    assert!(closed.load(Ordering::Acquire));
    assert!(!directory.path().join("job-001/capture").exists());
}

#[tokio::test]
async fn persistent_second_take_failure_keeps_published_prefix_and_cleans_session() {
    let directory = tempfile::tempdir().unwrap();
    let first = player_pov_request(&directory);
    let mut second = first.clone();
    second.take_index = 1;
    second.output_mp4 = directory.path().join("clip-2.mp4");
    let RuntimeHlaeCaptureProgram::PlayerPov(plan) = &mut second.capture_program else {
        unreachable!()
    };
    plan.start_tick = 14;
    plan.end_tick = 17;
    let first_output = first.output_mp4.clone();
    let second_output = second.output_mp4.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let launches = Arc::new(AtomicUsize::new(0));
    let orchestrator = RuntimeHlaeSessionOrchestrator::with_backends(
        Arc::new(PersistentFakeProcessLauncher {
            closed: Arc::clone(&closed),
            launches,
            fail_second: true,
        }),
        Arc::new(FakeEncoder::default()),
        Arc::new(FakeDiskPreflight),
    );
    let (first_progress, first_receiver) = recording_progress_channel();
    drop(first_receiver);
    let (mut session, _) = orchestrator
        .begin_persistent_with_progress(first, first_progress)
        .await
        .expect("first Take");
    let (second_progress, second_receiver) = recording_progress_channel();
    drop(second_receiver);

    let error = orchestrator
        .capture_next_persistent_with_progress(&mut session, second, second_progress)
        .await
        .expect_err("second Take must fail");
    assert!(error.to_string().contains("injected second Take failure"));

    orchestrator
        .abort_persistent(session)
        .expect("abort shared session");
    assert!(closed.load(Ordering::Acquire));
    assert_eq!(fs::read(&first_output).unwrap(), b"verified fake MP4");
    assert!(!second_output.exists());
    assert!(!directory.path().join("job-001/capture").exists());
}

#[tokio::test]
async fn preexisting_output_is_never_deleted_when_the_request_fails() {
    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Capture);
    fs::write(&request.output_mp4, b"owned by another task").unwrap();
    let job = request.managed_job_root.clone();
    let output = request.output_mp4.clone();

    RuntimeHlaeSessionOrchestrator::default()
        .run(request)
        .await
        .expect_err("no-clobber validation must fail before claiming the job");

    assert_eq!(fs::read(output).unwrap(), b"owned by another task");
    assert!(!job.exists());
}

#[cfg(windows)]
#[tokio::test]
async fn failed_session_cleanup_waits_for_a_late_audio_handle_release() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Capture);
    let audio = request
        .managed_job_root
        .join("capture")
        .join("take0000")
        .join("audio.wav");
    fs::create_dir_all(audio.parent().unwrap()).unwrap();
    fs::write(&audio, b"wav").unwrap();
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&audio)
        .unwrap();
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(locked);
    });

    cleanup_failed_session(&request)
        .await
        .expect("bounded cleanup retry");
    release.await.unwrap();

    assert!(!request.managed_job_root.exists());
}
