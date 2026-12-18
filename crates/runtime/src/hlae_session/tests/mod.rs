mod fakes_launcher;
mod fakes_support;
mod persistent_and_cleanup;
mod session_lifecycle;

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use vibe_cs_hlae::{
    CameraKeyframe, CameraPosition, CameraRotation, CameraShot, CaptureSettings,
    HlaeBundleLaunchInputs, HlaeDiscoverySource, HlaeInstallation, HlaePlan, HlaePlanMode,
    HlaePlayerPovCapturePlan, LaunchResolution, PositionInterpolation, RotationInterpolation,
};
use vibe_cs_platform_windows::ProcessCancellation;

use crate::HlaeTakeStabilityPolicy;

use super::{
    RuntimeHlaeCaptureProgram, RuntimeHlaeSessionOrchestrator, RuntimeHlaeSessionRequest,
    RuntimeHlaeSessionTimeouts, user_config::inherited_cs2_config_kind,
};

pub(super) fn plan(mode: HlaePlanMode, demo: PathBuf, output_directory: PathBuf) -> HlaePlan {
    HlaePlan {
        mode,
        tick_rate: 64.0,
        demo_path: demo,
        output_directory,
        pre_roll_ticks: 2,
        capture: CaptureSettings {
            fps: 1,
            width: 320,
            height: 240,
            record_wav: false,
            ..CaptureSettings::default()
        },
        presentation: vibe_cs_hlae::HlaeScenePresentation::default(),
        shots: vec![CameraShot {
            id: "opening".to_owned(),
            start_tick: 10,
            end_tick: 13,
            position_interpolation: PositionInterpolation::Linear,
            rotation_interpolation: RotationInterpolation::SphericalLinear,
            keyframes: [10, 11, 12, 13]
                .into_iter()
                .map(|tick| CameraKeyframe {
                    tick,
                    position: CameraPosition {
                        x: 1.0,
                        y: 2.0,
                        z: 3.0,
                    },
                    rotation: CameraRotation {
                        pitch: 0.0,
                        yaw: 0.0,
                        roll: 0.0,
                    },
                    fov: 90.0,
                })
                .collect(),
        }],
    }
}

pub(super) fn request(
    directory: &tempfile::TempDir,
    mode: HlaePlanMode,
) -> RuntimeHlaeSessionRequest {
    let demo = directory.path().join("major.dem");
    fs::write(&demo, b"demo").unwrap();
    let installation_root = directory.path().join("hlae");
    fs::create_dir_all(installation_root.join("x64")).unwrap();
    let hlae = installation_root.join("HLAE.exe");
    let hook = installation_root.join("x64/AfxHookSource2.dll");
    let game = directory.path().join("cs2.exe");
    let steam = directory.path().join("steam.exe");
    let user_config_directory = directory.path().join("steam-user/730/local/cfg");
    fs::create_dir_all(&user_config_directory).unwrap();
    fs::write(
        user_config_directory.join("cs2_user_convars_0_slot0.vcfg"),
        b"sensitivity=0.845927\ncl_crosshairsize=3.149234\n",
    )
    .unwrap();
    fs::write(
        user_config_directory.join("autoexec.cfg"),
        b"// user's personal autoexec\n",
    )
    .unwrap();
    fs::write(
        user_config_directory.join("cs2_user_keys_0_slot0.vcfg"),
        b"bind=MOUSE1:+attack\n",
    )
    .unwrap();
    fs::write(
        user_config_directory.join("cs2_user_convars_0_slot0_origin.vcfg"),
        b"stale migration backup",
    )
    .unwrap();
    fs::write(
        user_config_directory.join("gamestate_integration_private.cfg"),
        b"token=must-not-be-copied",
    )
    .unwrap();
    for path in [&hlae, &hook, &game, &steam] {
        fs::write(path, b"fixture").unwrap();
    }
    let managed_job_root = directory.path().join("job-001");
    RuntimeHlaeSessionRequest {
        job_id: uuid::Uuid::from_u128(1),
        take_index: 0,
        capture_program: RuntimeHlaeCaptureProgram::Camera(plan(
            mode,
            demo,
            managed_job_root.join("capture"),
        )),
        launch_inputs: HlaeBundleLaunchInputs {
            installation: HlaeInstallation {
                root: installation_root,
                executable: hlae,
                source2_hook: hook,
                source: HlaeDiscoverySource::Managed,
            },
            game_executable: game,
            steam_executable: steam,
            user_config_directory: Some(user_config_directory),
            resolution: LaunchResolution {
                width: 320,
                height: 240,
            },
        },
        verified_total_ticks: 20,
        managed_job_root,
        output_mp4: directory.path().join("clip.mp4"),
        target_bitrate_bps: 1_000_000,
        max_start_overshoot_ticks: 1,
        max_end_overshoot_ticks: 1,
        take_stability: HlaeTakeStabilityPolicy {
            poll_interval: Duration::from_millis(1),
            required_unchanged_polls: 2,
            timeout: Duration::from_millis(100),
        },
        timeouts: RuntimeHlaeSessionTimeouts::default(),
        cancellation: ProcessCancellation::default(),
    }
}

pub(super) fn player_pov_request(directory: &tempfile::TempDir) -> RuntimeHlaeSessionRequest {
    let mut request = request(directory, HlaePlanMode::Capture);
    let RuntimeHlaeCaptureProgram::Camera(camera) = &request.capture_program else {
        unreachable!()
    };
    request.capture_program = RuntimeHlaeCaptureProgram::PlayerPov(HlaePlayerPovCapturePlan {
        demo_path: camera.demo_path.clone(),
        output_directory: camera.output_directory.clone(),
        player_id: "76561198000000001".to_owned(),
        spectator_slot: 2,
        start_tick: 10,
        end_tick: 13,
        pre_roll_ticks: 2,
        tick_rate: 64.0,
        capture: camera.capture.clone(),
        presentation: vibe_cs_hlae::HlaePlayerPovPresentation::default(),
    });
    request
}

pub(super) fn write_test_tga(path: &Path, width: u16, height: u16) {
    let mut bytes = vec![0_u8; 18];
    bytes[2] = 2;
    bytes[12..14].copy_from_slice(&width.to_le_bytes());
    bytes[14..16].copy_from_slice(&height.to_le_bytes());
    bytes[16] = 24;
    bytes[17] = 0x20;
    bytes.resize(18 + usize::from(width) * usize::from(height) * 3, 0x40);
    fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn rejects_preview_before_creating_the_managed_job() {
    let directory = tempfile::tempdir().unwrap();
    let request = request(&directory, HlaePlanMode::Preview);
    let job = request.managed_job_root.clone();

    let error = RuntimeHlaeSessionOrchestrator::default()
        .run(request)
        .await
        .expect_err("preview cannot enter capture orchestration");

    assert!(error.to_string().contains("require capture mode"));
    assert!(!job.exists());
}

#[tokio::test]
async fn rejects_a_managed_launch_without_user_config_before_creating_the_job() {
    let directory = tempfile::tempdir().unwrap();
    let mut request = request(&directory, HlaePlanMode::Capture);
    request.launch_inputs.user_config_directory = None;
    let job = request.managed_job_root.clone();

    let error = RuntimeHlaeSessionOrchestrator::default()
        .run(request)
        .await
        .expect_err("managed launch must not fall back to default CS2 settings");

    assert!(error.to_string().contains("user configuration"));
    assert!(!job.exists());
}

#[test]
fn native_capture_disables_fsr_only_in_the_isolated_video_copy() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("user");
    let destination = directory.path().join("capture");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let video = concat!(
        "\"video.cfg\"\r\n{\r\n",
        "\t\"setting.videocfg_fsr_detail\"\t\t\"4\"\r\n",
        "\t\"setting.msaa_samples\"\t\t\"4\"\r\n",
        "// \"setting.videocfg_fsr_detail\" \"4\"\r\n}\r\n",
    );
    let convars = "cs2_user_convars_0_slot0.vcfg";
    std::fs::write(source.join("cs2_video.txt"), video).unwrap();
    std::fs::write(source.join(convars), video).unwrap();
    super::user_config::snapshot_cs2_user_config(&source, &destination).unwrap();
    let read = |dir: &std::path::Path, name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    assert_eq!(read(&source, "cs2_video.txt"), video);
    assert_eq!(read(&destination, convars), video);
    assert_eq!(
        read(&destination, "cs2_video.txt"),
        video.replacen("\"4\"", "\"0\"", 1)
    );
}

#[test]
fn inherits_only_engine_owned_cs2_setting_files() {
    for inherited in [
        "cs2_user_convars_0_slot0.vcfg",
        "cs2_user_keys_0_slot3.vcfg",
        "cs2_machine_convars.vcfg",
        "cs2_video.txt",
    ] {
        assert!(inherited_cs2_config_kind(std::ffi::OsStr::new(inherited)).is_some());
    }
    for private_or_stale in [
        "autoexec.cfg",
        "gamestate_integration_private.cfg",
        "cs2_user_convars_0_slot0_origin.vcfg",
        "cs2_user_convars_0_slot0.vcfg_lastclouded",
    ] {
        assert!(inherited_cs2_config_kind(std::ffi::OsStr::new(private_or_stale)).is_none());
    }
}
