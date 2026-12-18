use std::{
    path::PathBuf,
    sync::{
        Arc, Barrier, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
    },
    time::Duration,
};

use vibe_cs_hlae::LaunchResolution;
use vibe_cs_platform_windows::{PlatformError, ProcessCancellation};

use super::super::{
    HlaeTakeMp4EncodeError, RuntimeHlaePort, RuntimeManagedHlaeProcess,
    encoder::{decode_hlae_frames_ordered, take_frame_rate},
    process::managed_hlae_process_tree_spec,
};

#[test]
fn subframe_wav_rounding_keeps_the_capture_clock() {
    // 188 frames and 149908 samples were previously interpreted as 60.197 fps,
    // skipping image 153 of a 180-frame edit.
    for samples in [149_908, 150_400, 150_908] {
        let rate = take_frame_rate(60, 188, 48_000, samples).unwrap();
        assert_eq!((rate.numerator, rate.denominator), (60, 1));
    }
}

#[test]
fn audio_matched_rate_preserves_the_complete_wav_duration_after_frame_drops() {
    let rate = take_frame_rate(60, 690, 44_100, 617_400).unwrap();
    let video_seconds = 690.0 * f64::from(rate.denominator) / f64::from(rate.numerator);
    let audio_seconds = 617_400.0 / 44_100.0;
    assert!((video_seconds - audio_seconds).abs() < 0.001);
}

#[test]
fn ordered_frame_pipeline_writes_in_index_order_when_decodes_finish_out_of_order() {
    #[derive(Default)]
    struct CompletionState {
        stage: usize,
        order: Vec<usize>,
    }

    let frames = (0..4)
        .map(|index| PathBuf::from(format!("{index:05}.tga")))
        .collect::<Vec<_>>();
    let completion = Arc::new((Mutex::new(CompletionState::default()), Condvar::new()));
    let decoder_completion = Arc::clone(&completion);
    let mut written = Vec::new();

    decode_hlae_frames_ordered(
        &frames,
        3,
        &ProcessCancellation::default(),
        &move |index, _path| {
            let (state, changed) = &*decoder_completion;
            let mut state = state.lock().expect("completion state");
            let required_stage = match index {
                0 => 2,
                1 => 1,
                _ => 0,
            };
            state = changed
                .wait_while(state, |state| state.stage < required_stage)
                .expect("completion state");
            state.order.push(index);
            state.stage += 1;
            changed.notify_all();
            Ok(vec![u8::try_from(index).expect("test index")])
        },
        |index, frame| {
            written.push((index, frame[0]));
            Ok(())
        },
    )
    .expect("ordered decode pipeline");

    assert_eq!(
        completion.0.lock().expect("completion state").order,
        vec![2, 1, 0, 3]
    );
    assert_eq!(written, vec![(0, 0), (1, 1), (2, 2), (3, 3)]);
}

#[test]
fn ordered_frame_pipeline_bounds_concurrency_and_decoded_frames_to_its_worker_window() {
    const WORKERS: usize = 4;
    let frames = (0..16)
        .map(|index| PathBuf::from(format!("{index:05}.tga")))
        .collect::<Vec<_>>();
    let first_window = Arc::new(Barrier::new(WORKERS));
    let active_decodes = Arc::new(AtomicUsize::new(0));
    let maximum_active_decodes = Arc::new(AtomicUsize::new(0));
    let decoded_frames = Arc::new(AtomicUsize::new(0));
    let written_frames = Arc::new(AtomicUsize::new(0));
    let maximum_resident_frames = Arc::new(AtomicUsize::new(0));

    decode_hlae_frames_ordered(
        &frames,
        WORKERS,
        &ProcessCancellation::default(),
        &{
            let first_window = Arc::clone(&first_window);
            let active_decodes = Arc::clone(&active_decodes);
            let maximum_active_decodes = Arc::clone(&maximum_active_decodes);
            let decoded_frames = Arc::clone(&decoded_frames);
            let written_frames = Arc::clone(&written_frames);
            let maximum_resident_frames = Arc::clone(&maximum_resident_frames);
            move |index, _path| {
                let active = active_decodes.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                maximum_active_decodes.fetch_max(active, AtomicOrdering::SeqCst);
                if index < WORKERS {
                    first_window.wait();
                }
                std::thread::sleep(Duration::from_millis(2));
                active_decodes.fetch_sub(1, AtomicOrdering::SeqCst);
                let decoded = decoded_frames.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                let resident = decoded - written_frames.load(AtomicOrdering::SeqCst);
                maximum_resident_frames.fetch_max(resident, AtomicOrdering::SeqCst);
                Ok(vec![u8::try_from(index).expect("test index")])
            }
        },
        {
            let written_frames = Arc::clone(&written_frames);
            move |_index, _frame| {
                std::thread::sleep(Duration::from_millis(2));
                written_frames.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(())
            }
        },
    )
    .expect("bounded ordered decode pipeline");

    assert_eq!(maximum_active_decodes.load(AtomicOrdering::SeqCst), WORKERS);
    assert!(
        maximum_resident_frames.load(AtomicOrdering::SeqCst) <= WORKERS,
        "the sliding window must bound decoded frames independently of sequence length"
    );
    assert_eq!(written_frames.load(AtomicOrdering::SeqCst), frames.len());
}

#[test]
fn ordered_frame_pipeline_stops_and_joins_every_worker_on_the_first_decode_error() {
    const WORKERS: usize = 3;
    let frames = (0..100)
        .map(|index| PathBuf::from(format!("{index:05}.tga")))
        .collect::<Vec<_>>();
    let first_window = Arc::new(Barrier::new(WORKERS));
    let active_decodes = Arc::new(AtomicUsize::new(0));
    let started_decodes = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));

    let error = decode_hlae_frames_ordered(
        &frames,
        WORKERS,
        &ProcessCancellation::default(),
        &{
            let first_window = Arc::clone(&first_window);
            let active_decodes = Arc::clone(&active_decodes);
            let started_decodes = Arc::clone(&started_decodes);
            move |index, _path| {
                started_decodes.fetch_add(1, AtomicOrdering::SeqCst);
                active_decodes.fetch_add(1, AtomicOrdering::SeqCst);
                first_window.wait();
                if index == 1 {
                    active_decodes.fetch_sub(1, AtomicOrdering::SeqCst);
                    return Err(HlaeTakeMp4EncodeError::DecodePipeline(
                        "synthetic decoder failure".to_owned(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
                active_decodes.fetch_sub(1, AtomicOrdering::SeqCst);
                Ok(vec![0])
            }
        },
        {
            let writes = Arc::clone(&writes);
            move |_index, _frame| {
                writes.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(())
            }
        },
    )
    .expect_err("first decoder error must stop the pipeline");

    assert!(matches!(
        error,
        HlaeTakeMp4EncodeError::DecodePipeline(message)
            if message == "synthetic decoder failure"
    ));
    assert_eq!(started_decodes.load(AtomicOrdering::SeqCst), WORKERS);
    assert_eq!(active_decodes.load(AtomicOrdering::SeqCst), 0);
    assert_eq!(writes.load(AtomicOrdering::SeqCst), 0);
}

#[test]
fn ordered_frame_pipeline_stops_dispatching_and_joins_workers_when_cancelled() {
    const WORKERS: usize = 3;
    let frames = (0..100)
        .map(|index| PathBuf::from(format!("{index:05}.tga")))
        .collect::<Vec<_>>();
    let cancellation = ProcessCancellation::default();
    let cancellation_trigger = cancellation.clone();
    let first_window = Arc::new(Barrier::new(WORKERS));
    let active_decodes = Arc::new(AtomicUsize::new(0));
    let started_decodes = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));

    let error = decode_hlae_frames_ordered(
        &frames,
        WORKERS,
        &cancellation,
        &{
            let first_window = Arc::clone(&first_window);
            let active_decodes = Arc::clone(&active_decodes);
            let started_decodes = Arc::clone(&started_decodes);
            move |index, _path| {
                started_decodes.fetch_add(1, AtomicOrdering::SeqCst);
                active_decodes.fetch_add(1, AtomicOrdering::SeqCst);
                first_window.wait();
                if index == 0 {
                    cancellation_trigger.cancel();
                }
                std::thread::sleep(Duration::from_millis(20));
                active_decodes.fetch_sub(1, AtomicOrdering::SeqCst);
                Ok(vec![0])
            }
        },
        {
            let writes = Arc::clone(&writes);
            move |_index, _frame| {
                writes.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(())
            }
        },
    )
    .expect_err("cancelled decode pipeline must stop");

    assert!(matches!(
        error,
        HlaeTakeMp4EncodeError::Platform(PlatformError::Cancelled { process_id: None })
    ));
    assert_eq!(started_decodes.load(AtomicOrdering::SeqCst), WORKERS);
    assert_eq!(active_decodes.load(AtomicOrdering::SeqCst), 0);
    assert_eq!(writes.load(AtomicOrdering::SeqCst), 0);
}

struct ManagedLaunchFixture {
    _directory: tempfile::TempDir,
    invocation: vibe_cs_hlae::HlaeCustomLoaderInvocation,
    cs2_executable: PathBuf,
}

fn managed_launch_fixture() -> ManagedLaunchFixture {
    let directory = tempfile::tempdir().expect("temporary launch fixture");
    let root = directory.path();
    let hlae_root = root.join("hlae");
    let hlae_executable = hlae_root.join("HLAE.exe");
    let hook_library = hlae_root.join("x64").join("AfxHookSource2.dll");
    let cs2_executable = root.join("game").join("bin").join("win64").join("cs2.exe");
    let steam_executable = root.join("steam").join("steam.exe");
    let moviemaking_config_root = root.join("moviemaking");
    for parent in [
        hlae_executable.parent().expect("HLAE parent"),
        hook_library.parent().expect("hook parent"),
        cs2_executable.parent().expect("CS2 parent"),
        steam_executable.parent().expect("Steam parent"),
        moviemaking_config_root.as_path(),
    ] {
        std::fs::create_dir_all(parent).expect("launch fixture directory");
    }
    for file in [
        &hlae_executable,
        &hook_library,
        &cs2_executable,
        &steam_executable,
    ] {
        std::fs::write(file, b"test fixture").expect("launch fixture file");
    }
    let installation = vibe_cs_hlae::HlaeInstallation {
        root: hlae_root,
        executable: hlae_executable,
        source2_hook: hook_library,
        source: vibe_cs_hlae::HlaeDiscoverySource::Managed,
    };
    let profile = RuntimeHlaePort::launch_profile(
        &installation,
        &cs2_executable,
        &steam_executable,
        &moviemaking_config_root,
        LaunchResolution {
            width: 1280,
            height: 720,
        },
    )
    .expect("typed launch profile");
    let demo = root.join("fixture.dem");
    let commands = moviemaking_config_root.join("vibe_cs_commands.xml");
    let bridge = moviemaking_config_root.join(vibe_cs_hlae::HLAE_MIRV_BRIDGE_FILE_NAME);
    for file in [&demo, &commands, &bridge] {
        std::fs::write(file, b"managed session fixture").expect("managed session artifact");
    }
    let bootstrap = vibe_cs_hlae::compile_hlae_managed_session_bootstrap(
        &moviemaking_config_root,
        &demo,
        &commands,
        &bridge,
    )
    .expect("typed managed session bootstrap");
    std::fs::create_dir_all(bootstrap.path().parent().expect("bootstrap parent"))
        .expect("bootstrap cfg directory");
    std::fs::write(bootstrap.path(), bootstrap.contents()).expect("published bootstrap");
    let invocation = vibe_cs_hlae::build_hlae_managed_session_invocation(&profile, &bootstrap)
        .expect("typed managed-session custom-loader invocation");
    ManagedLaunchFixture {
        _directory: directory,
        invocation,
        cs2_executable,
    }
}

#[tokio::test]
async fn managed_hlae_launch_rejects_an_unbounded_game_discovery_wait_before_spawning() {
    for timeout in [Duration::ZERO, Duration::from_secs(301)] {
        let fixture = managed_launch_fixture();
        let error = RuntimeManagedHlaeProcess::launch(
            &fixture.invocation,
            &fixture.cs2_executable,
            timeout,
            &ProcessCancellation::default(),
        )
        .await
        .expect_err("game discovery timeout must be bounded");

        assert!(matches!(error, PlatformError::InvalidInput(_)));
    }
}

#[tokio::test]
async fn managed_hlae_launch_honors_cancellation_before_touching_a_process() {
    let fixture = managed_launch_fixture();
    let cancellation = ProcessCancellation::default();
    cancellation.cancel();

    let error = RuntimeManagedHlaeProcess::launch(
        &fixture.invocation,
        &fixture.cs2_executable,
        Duration::from_secs(1),
        &cancellation,
    )
    .await
    .expect_err("pre-cancelled HLAE launch must not start a process");

    assert!(matches!(
        error,
        PlatformError::Cancelled { process_id: None }
    ));
}

#[test]
fn managed_hlae_spec_preserves_the_typed_invocation_as_literal_argv() {
    let fixture = managed_launch_fixture();
    let actual = managed_hlae_process_tree_spec(&fixture.invocation)
        .expect("runtime managed process specification");
    let mut expected =
        vibe_cs_platform_windows::ProcessTreeSpec::new(fixture.invocation.executable())
            .expect("expected direct executable");
    for argument in fixture.invocation.arguments() {
        expected = expected
            .arg(argument.clone())
            .expect("expected literal argument");
    }
    expected = expected.track_direct_child();

    assert_eq!(actual, expected);
    assert!(fixture.invocation.arguments().iter().all(|argument| {
        argument
            .to_str()
            .is_none_or(|value| !value.contains("+exec"))
    }));
    assert!(fixture.invocation.arguments().iter().any(|argument| {
        argument
            .to_str()
            .is_some_and(|value| value.contains("+mirv_script_load"))
    }));
    assert!(
        !format!("{actual:?}")
            .to_ascii_lowercase()
            .contains("powershell")
    );
}

#[tokio::test]
async fn managed_hlae_launch_rejects_a_non_cs2_identity_before_spawning() {
    let fixture = managed_launch_fixture();
    let wrong_executable = fixture
        .cs2_executable
        .parent()
        .expect("CS2 parent")
        .join("not-cs2.exe");
    std::fs::write(&wrong_executable, b"wrong process identity").expect("wrong executable fixture");

    let error = RuntimeManagedHlaeProcess::launch(
        &fixture.invocation,
        &wrong_executable,
        Duration::from_secs(1),
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("managed launch must bind only an exact cs2.exe identity");

    assert!(matches!(error, PlatformError::InvalidInput(_)));
}

#[tokio::test]
async fn managed_hlae_launch_rejects_a_cs2_path_that_differs_from_the_typed_invocation() {
    let fixture = managed_launch_fixture();
    let other_cs2 = fixture
        .cs2_executable
        .parent()
        .expect("CS2 parent")
        .join("other-installation")
        .join("cs2.exe");
    std::fs::create_dir_all(other_cs2.parent().expect("other CS2 parent"))
        .expect("other CS2 directory");
    std::fs::write(&other_cs2, b"other cs2 identity").expect("other CS2 fixture");

    let error = RuntimeManagedHlaeProcess::launch(
        &fixture.invocation,
        &other_cs2,
        Duration::from_secs(1),
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("discovery identity must match the typed -programPath");

    assert!(matches!(error, PlatformError::InvalidInput(_)));
}

#[cfg(windows)]
#[tokio::test]
async fn managed_hlae_launch_reaches_the_windows_job_backend() {
    let fixture = managed_launch_fixture();

    let error = RuntimeManagedHlaeProcess::launch(
        &fixture.invocation,
        &fixture.cs2_executable,
        Duration::from_millis(1),
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("the fixture HLAE.exe is intentionally not a PE executable");

    assert!(
        !matches!(error, PlatformError::Unsupported),
        "Windows launch must route through the Job Object backend"
    );
}
