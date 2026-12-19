use std::path::PathBuf;

use super::*;
use crate::{
    CameraKeyframe, CameraPosition, CameraRotation, CameraShot, CaptureLayers, CaptureSettings,
    HlaeDiscoverySource, HlaeHudVisibility, HlaeInstallation, HlaeRadarVisibility,
    HlaeScenePresentation, HlaeVoicePolicy, LaunchResolution,
};

fn plan(mode: HlaePlanMode, output: PathBuf) -> HlaePlan {
    HlaePlan {
        mode,
        tick_rate: 64.0,
        demo_path: PathBuf::from("match.dem"),
        output_directory: output,
        pre_roll_ticks: 128,
        capture: CaptureSettings {
            layers: CaptureLayers {
                screen: true,
                world: true,
                depth: true,
            },
            ..CaptureSettings::default()
        },
        presentation: HlaeScenePresentation::default(),
        shots: vec![CameraShot {
            id: "opening".to_owned(),
            start_tick: 1_000,
            end_tick: 1_300,
            position_interpolation: PositionInterpolation::Cubic,
            rotation_interpolation: RotationInterpolation::SphericalCubic,
            keyframes: [1_000, 1_100, 1_200, 1_300]
                .into_iter()
                .map(|tick| CameraKeyframe {
                    tick,
                    position: CameraPosition {
                        x: 1.0,
                        y: 2.0,
                        z: 3.0,
                    },
                    rotation: CameraRotation {
                        pitch: 4.0,
                        yaw: 5.0,
                        roll: 6.0,
                    },
                    fov: 90.0,
                })
                .collect(),
        }],
    }
}

#[test]
fn preview_is_a_non_recording_dry_run() {
    let root = tempfile::tempdir().unwrap();
    let compiled = compile_hlae_plan(
        &plan(HlaePlanMode::Preview, root.path().join("capture")),
        root.path(),
    )
    .unwrap();

    assert!(
        compiled
            .command_system
            .contents
            .contains("mirv_campath load")
    );
    assert!(
        compiled
            .command_system
            .contents
            .contains("mirv_campath draw enabled 1")
    );
    assert!(!compiled.command_system.contents.contains("record start"));
    assert!(!compiled.command_system.contents.contains("ffmpeg"));
}

#[test]
fn capture_uses_lossless_sequences_and_fixed_whitelisted_commands() {
    let root = tempfile::tempdir().unwrap();
    let compiled = compile_hlae_plan(
        &plan(HlaePlanMode::Capture, root.path().join("capture")),
        root.path(),
    )
    .unwrap();

    let xml = &compiled.command_system.contents;
    assert!(xml.contains("afxClassic"));
    assert!(xml.contains("vibeDepth"));
    assert!(xml.contains("vibeWorld"));
    assert!(xml.contains("mirv_streams edit vibeWorld drawHud 0"));
    assert!(xml.contains("mirv_streams edit vibeWorld drawViewmodel 0"));
    assert!(!xml.contains("vibe_world"));
    assert!(!xml.contains("vibe_depth"));
    assert!(xml.contains("demo_ui_mode 0; gameui_hide; cl_showdemooverlay 0"));
    assert!(xml.contains("record start"));
    assert!(xml.contains("record end"));
    assert!(xml.contains("<c tick=\"1300\"><body>mirv_streams record end"));
    assert!(!xml.to_ascii_lowercase().contains("ffmpeg"));
}

#[test]
fn an_observer_capture_applies_and_restores_the_shared_scene_grammar() {
    let root = tempfile::tempdir().unwrap();
    let mut authored = plan(HlaePlanMode::Capture, root.path().join("capture"));
    authored.presentation = HlaeScenePresentation {
        radar: HlaeRadarVisibility::Hidden,
        hud: HlaeHudVisibility::DeathNoticesOnly,
        flash_alpha: 102,
        voice: HlaeVoicePolicy::TargetOnly,
        voice_target_slot: Some(7),
    };
    let compiled = compile_hlae_plan(&authored, root.path()).unwrap();
    let xml = &compiled.command_system.contents;

    // The same fixed strings the player-POV compiler emits.
    assert!(xml.contains("cl_drawhud_force_radar -1"));
    assert!(xml.contains("cl_draw_only_deathnotices 1"));
    assert!(xml.contains("mirv_noflash 0.6"));
    assert!(xml.contains("tv_listen_voice_indices 64"));
    // A camera path carries its own per-keyframe field of view, so an
    // observer capture must never touch the two POV-only controls.
    assert!(!xml.contains("mirv_viewmodel"));
    assert!(!xml.contains("mirv_fov handleZoom"));

    let applied = xml.find("cl_drawhud_force_radar -1").unwrap();
    let restored = xml.find("cl_drawhud_force_radar 0").unwrap();
    let capture_start = xml.find("mirv_streams record start").unwrap();
    let capture_end = xml.find("mirv_streams record end").unwrap();
    assert!(applied < capture_start);
    assert!(capture_end < restored);
}

#[test]
fn a_neutral_observer_capture_leaves_the_running_session_alone() {
    let root = tempfile::tempdir().unwrap();
    let compiled = compile_hlae_plan(
        &plan(HlaePlanMode::Capture, root.path().join("capture")),
        root.path(),
    )
    .unwrap();
    let xml = &compiled.command_system.contents;

    assert!(xml.contains("cl_drawhud_force_radar 1"));
    assert!(xml.contains("cl_draw_only_deathnotices 0"));
    assert!(xml.contains("snd_voipvolume 1"));
}

#[test]
fn a_preview_never_changes_the_scene_it_is_only_drawing() {
    let root = tempfile::tempdir().unwrap();
    let mut authored = plan(HlaePlanMode::Preview, root.path().join("capture"));
    authored.presentation = HlaeScenePresentation {
        radar: HlaeRadarVisibility::Hidden,
        ..HlaeScenePresentation::default()
    };
    let compiled = compile_hlae_plan(&authored, root.path()).unwrap();

    assert!(
        !compiled
            .command_system
            .contents
            .contains("cl_drawhud_force_radar")
    );
}

#[test]
fn an_observer_capture_never_isolates_a_voice_without_a_parser_backed_slot() {
    let root = tempfile::tempdir().unwrap();
    let mut authored = plan(HlaePlanMode::Capture, root.path().join("capture"));
    authored.presentation = HlaeScenePresentation {
        voice: HlaeVoicePolicy::TargetOnly,
        voice_target_slot: None,
        ..HlaeScenePresentation::default()
    };

    assert!(compile_hlae_plan(&authored, root.path()).is_err());
}

#[test]
fn capture_arms_the_camera_before_start_and_stops_before_teardown() {
    let root = tempfile::tempdir().unwrap();
    let compiled = compile_hlae_plan(
        &plan(HlaePlanMode::Capture, root.path().join("capture")),
        root.path(),
    )
    .unwrap();
    let xml = &compiled.command_system.contents;

    let camera_start = xml.find("mirv_campath load").unwrap();
    let capture_start = xml.find("mirv_streams record name").unwrap();
    let capture_end = xml.find("mirv_streams record end").unwrap();
    let pause_after_capture = xml.find("mirv_streams record end; demo_pause").unwrap();
    let camera_end = xml.rfind("mirv_campath enabled 0").unwrap();

    assert!(camera_start < capture_start);
    assert!(capture_end < camera_end);
    assert_eq!(capture_end, pause_after_capture);
}

#[test]
fn capture_compensates_the_post_view_command_phase_without_moving_camera_keys() {
    let root = tempfile::tempdir().unwrap();
    let mut authored = plan(HlaePlanMode::Capture, root.path().join("capture"));
    for (rate, advance) in [(64., "0.015625000"), (128., "0.007812500")] {
        authored.tick_rate = rate;
        let compiled = compile_hlae_plan(&authored, root.path()).unwrap();
        assert_eq!(compiled.first_tick, 1000);
        let xml = &compiled.command_system.contents;
        assert_eq!(xml.matches(r#"<c tick="999">"#).count(), 2);
        assert!(xml.contains(&format!("edit start delta+{advance};")));
        assert!(compiled.bootstrap_config.contents.contains(&format!(
            "host_framerate {rate}; mirv_cmd edit startTick 879.75\ndemo_gototick 872"
        )));
        assert!(xml.contains(r#"<c tick="880">"#));
        assert_eq!(xml.matches("mirv_campath hold 1").count(), 2);
        assert_eq!(xml.matches("mirv_streams record start</body>").count(), 1);
        assert!(xml.contains("mirv_campath hold 0"));
        assert!(xml.contains("demo_pause; host_framerate 0"));
    }
    authored.pre_roll_ticks = 0;
    let xml = compile_hlae_plan(&authored, root.path())
        .unwrap()
        .command_system
        .contents;
    assert!(!xml.contains("edit start delta+"));
    assert!(xml.contains(r#"<c tick="1000">"#));
}

#[test]
fn camera_xml_uses_relative_sixty_four_tick_time_and_hlae_axes() {
    let root = tempfile::tempdir().unwrap();
    let compiled = compile_hlae_plan(
        &plan(HlaePlanMode::Preview, root.path().join("capture")),
        root.path(),
    )
    .unwrap();
    let xml = &compiled.camera_paths[0].contents;
    assert!(xml.contains("t=\"1.562500\""));
    assert!(xml.contains("rx=\"6.000000\" ry=\"4.000000\" rz=\"5.000000\""));
}

#[test]
fn free_camera_capture_uses_linear_position_rotation_and_fov() {
    let root = tempfile::tempdir().unwrap();
    let mut plan = plan(HlaePlanMode::Capture, root.path().join("capture"));
    let shot = &mut plan.shots[0];
    shot.position_interpolation = PositionInterpolation::LinearWithFov;
    shot.rotation_interpolation = RotationInterpolation::SphericalLinear;
    shot.keyframes.drain(1..3);
    shot.keyframes[1].fov = 60.;
    let compiled = compile_hlae_plan(&plan, root.path()).unwrap();
    let xml = &compiled.camera_paths[0].contents;
    assert!(xml.contains(r#"positionInterp="linear" rotationInterp="sLinear" fovInterp="linear""#));
    assert!(xml.contains(r#"fov="60.000000""#));
}

#[test]
fn camera_xml_uses_the_demo_tick_rate() {
    let root = tempfile::tempdir().unwrap();
    let mut plan = plan(HlaePlanMode::Preview, root.path().join("capture"));
    plan.tick_rate = 128.0;
    let compiled = compile_hlae_plan(&plan, root.path()).unwrap();

    assert!(compiled.camera_paths[0].contents.contains("t=\"0.781250\""));
}

#[test]
fn launch_profile_cannot_drop_insecure_mode() {
    let root = tempfile::tempdir().unwrap();
    let hlae = root.path().join("HLAE.exe");
    let hook = root.path().join("x64/AfxHookSource2.dll");
    let cs2 = root.path().join("cs2.exe");
    let steam = root.path().join("Steam/steam.exe");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::create_dir_all(steam.parent().unwrap()).unwrap();
    for path in [&hlae, &hook, &cs2, &steam] {
        std::fs::write(path, b"stub").unwrap();
    }
    let installation = HlaeInstallation {
        root: root.path().to_path_buf(),
        executable: hlae,
        source2_hook: hook,
        source: HlaeDiscoverySource::Managed,
    };
    let profile = build_hlae_launch_profile(
        &installation,
        &cs2,
        &steam,
        &root.path().join("mmcfg"),
        LaunchResolution {
            width: 1920,
            height: 1080,
        },
    )
    .unwrap();

    assert!(profile.arguments.iter().any(|item| item == "-insecure"));
    assert!(profile.safety.vac_servers_prohibited);
    assert!(profile.safety.demo_playback_only);
}

#[test]
fn launch_profile_rejects_dimensions_the_native_encoder_cannot_publish() {
    let root = tempfile::tempdir().unwrap();
    let hlae = root.path().join("HLAE.exe");
    let hook = root.path().join("x64/AfxHookSource2.dll");
    let cs2 = root.path().join("cs2.exe");
    let steam = root.path().join("Steam/steam.exe");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::create_dir_all(steam.parent().unwrap()).unwrap();
    for path in [&hlae, &hook, &cs2, &steam] {
        std::fs::write(path, b"stub").unwrap();
    }
    let installation = HlaeInstallation {
        root: root.path().to_path_buf(),
        executable: hlae,
        source2_hook: hook,
        source: HlaeDiscoverySource::Managed,
    };

    assert!(
        build_hlae_launch_profile(
            &installation,
            &cs2,
            &steam,
            &root.path().join("mmcfg"),
            LaunchResolution {
                width: 4_097,
                height: 2_304,
            },
        )
        .is_err()
    );
}
