use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
};

use sha2::{Digest as _, Sha256};

use crate::{
    CameraKeyframe, CameraPosition, CameraRotation, CameraShot, CaptureSettings, GeneratedArtifact,
    HLAE_BUNDLE_LAUNCH_PROFILE_FILE, HLAE_BUNDLE_MANIFEST_FILE, HLAE_BUNDLE_README_FILE,
    HlaeBundleLaunchHandoff, HlaeBundleLaunchInputs, HlaeBundleManifest, HlaeDiscoverySource,
    HlaeError, HlaeInstallation, HlaePlan, HlaePlanMode, LaunchResolution, PositionInterpolation,
    RotationInterpolation, compile_hlae_plan,
};

use super::{export_hlae_plan, handoff::compile_handoff};

fn plan(output: PathBuf) -> HlaePlan {
    HlaePlan {
        mode: HlaePlanMode::Preview,
        tick_rate: 64.0,
        demo_path: PathBuf::from("match.dem"),
        output_directory: output,
        pre_roll_ticks: 128,
        capture: CaptureSettings::default(),
        presentation: crate::HlaeScenePresentation::default(),
        shots: vec![CameraShot {
            id: "shot_1".to_owned(),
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

fn launch_inputs(root: &Path) -> HlaeBundleLaunchInputs {
    let installation_root = root.join("HLAE");
    let executable = installation_root.join("HLAE.exe");
    let source2_hook = installation_root.join("x64/AfxHookSource2.dll");
    let game_executable = root.join("game/bin/win64/cs2.exe");
    let steam_executable = root.join("Steam/steam.exe");
    fs::create_dir_all(source2_hook.parent().unwrap()).unwrap();
    fs::create_dir_all(game_executable.parent().unwrap()).unwrap();
    fs::create_dir_all(steam_executable.parent().unwrap()).unwrap();
    fs::write(&executable, b"hlae").unwrap();
    fs::write(&source2_hook, b"hook").unwrap();
    fs::write(&game_executable, b"cs2").unwrap();
    fs::write(&steam_executable, b"steam").unwrap();
    HlaeBundleLaunchInputs {
        installation: HlaeInstallation {
            root: installation_root,
            executable,
            source2_hook,
            source: HlaeDiscoverySource::Managed,
        },
        game_executable,
        steam_executable,
        user_config_directory: None,
        resolution: LaunchResolution {
            width: 1920,
            height: 1080,
        },
    }
}

fn expected_artifacts(
    plan: &HlaePlan,
    root: &Path,
    bundle_name: &str,
    inputs: &HlaeBundleLaunchInputs,
) -> Vec<GeneratedArtifact> {
    let destination = root.join(bundle_name);
    let compiled = compile_hlae_plan(plan, &destination).unwrap();
    let handoff = compile_handoff(plan, &destination, inputs).unwrap();
    std::iter::once(compiled.bootstrap_config)
        .chain(std::iter::once(compiled.command_system))
        .chain(compiled.camera_paths)
        .chain(handoff)
        .collect()
}

#[test]
fn exports_a_complete_reviewable_bundle() {
    let root = tempfile::tempdir().unwrap();
    let inputs = launch_inputs(root.path());
    let exported = export_hlae_plan(
        &plan(root.path().join("capture")),
        root.path(),
        "session_1",
        &inputs,
    )
    .unwrap();

    assert_eq!(exported.files.len(), 6);
    assert!(exported.directory.join("vibe_cs_hlae.cfg").is_file());
    assert!(exported.directory.join("vibe_cs_commands.xml").is_file());
    assert!(exported.directory.join("camera_shot_1.xml").is_file());
    let manifest: HlaeBundleManifest =
        serde_json::from_str(&fs::read_to_string(&exported.completion_marker).unwrap()).unwrap();
    let manifest_json = serde_json::to_value(&manifest).unwrap();
    let mut invalid_manifest = manifest_json;
    invalid_manifest
        .as_object_mut()
        .unwrap()
        .insert("unexpected".to_owned(), serde_json::json!(true));
    assert!(serde_json::from_value::<HlaeBundleManifest>(invalid_manifest).is_err());
    assert_eq!(manifest.artifacts.len(), 5);
    for artifact in manifest.artifacts {
        let contents = fs::read(exported.directory.join(&artifact.path)).unwrap();
        assert_eq!(artifact.size, u64::try_from(contents.len()).unwrap());
        assert_eq!(artifact.sha256, hex::encode(Sha256::digest(contents)));
    }

    let error = export_hlae_plan(
        &plan(root.path().join("capture")),
        root.path(),
        "session_1",
        &inputs,
    )
    .unwrap_err();
    assert!(matches!(error, HlaeError::ArtifactBundleExists(_)));
}

#[test]
fn exports_a_typed_offline_launch_handoff() {
    let root = tempfile::tempdir().unwrap();
    let inputs = launch_inputs(root.path());

    let exported = export_hlae_plan(
        &plan(root.path().join("capture")),
        root.path(),
        "session_handoff",
        &inputs,
    )
    .unwrap();

    let handoff: HlaeBundleLaunchHandoff = serde_json::from_str(
        &fs::read_to_string(exported.directory.join(HLAE_BUNDLE_LAUNCH_PROFILE_FILE)).unwrap(),
    )
    .unwrap();
    let handoff_json = serde_json::to_value(&handoff).unwrap();
    let mut invalid_handoff = handoff_json;
    invalid_handoff
        .as_object_mut()
        .unwrap()
        .insert("unexpected".to_owned(), serde_json::json!(true));
    assert!(serde_json::from_value::<HlaeBundleLaunchHandoff>(invalid_handoff).is_err());
    assert!(
        handoff
            .launch_profile
            .arguments
            .iter()
            .any(|value| value == "-insecure")
    );
    assert!(handoff.launch_profile.safety.vac_servers_prohibited);
    assert!(exported.directory.join(HLAE_BUNDLE_README_FILE).is_file());
    let manifest: HlaeBundleManifest =
        serde_json::from_str(&fs::read_to_string(exported.completion_marker).unwrap()).unwrap();
    assert!(
        manifest
            .artifacts
            .iter()
            .any(|item| item.path == HLAE_BUNDLE_README_FILE)
    );
    assert!(
        manifest
            .artifacts
            .iter()
            .any(|item| item.path == HLAE_BUNDLE_LAUNCH_PROFILE_FILE)
    );
}

#[test]
fn rejects_a_launch_resolution_that_differs_from_the_capture_contract() {
    let root = tempfile::tempdir().unwrap();
    let mut inputs = launch_inputs(root.path());
    inputs.resolution = LaunchResolution {
        width: 1280,
        height: 720,
    };

    let error = export_hlae_plan(
        &plan(root.path().join("capture")),
        root.path(),
        "resolution_mismatch",
        &inputs,
    )
    .unwrap_err();

    assert!(matches!(error, HlaeError::InvalidPlan(message) if message.contains("dimensions")));
    assert!(!root.path().join("resolution_mismatch").exists());
}

#[test]
fn never_overwrites_an_existing_bundle() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("session_1");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("keep.txt"), b"keep").unwrap();
    let inputs = launch_inputs(root.path());

    let error = export_hlae_plan(
        &plan(root.path().join("capture")),
        root.path(),
        "session_1",
        &inputs,
    )
    .unwrap_err();

    assert!(matches!(error, HlaeError::ArtifactBundleConflict { .. }));
    assert_eq!(fs::read(destination.join("keep.txt")).unwrap(), b"keep");
    assert!(!destination.join(HLAE_BUNDLE_MANIFEST_FILE).exists());
}

#[test]
fn resumes_an_exact_incomplete_bundle_without_overwriting() {
    let root = tempfile::tempdir().unwrap();
    let inputs = launch_inputs(root.path());
    let plan = plan(root.path().join("capture"));
    let destination = root.path().join("interrupted");
    fs::create_dir(&destination).unwrap();
    let expected = expected_artifacts(&plan, root.path(), "interrupted", &inputs);
    for artifact in expected.iter().take(2) {
        fs::write(&artifact.path, &artifact.contents).unwrap();
    }
    let preserved = fs::read(&expected[0].path).unwrap();

    let exported = export_hlae_plan(&plan, root.path(), "interrupted", &inputs).unwrap();

    assert_eq!(fs::read(&expected[0].path).unwrap(), preserved);
    assert!(exported.completion_marker.is_file());
    assert_eq!(exported.files.len(), expected.len() + 1);
}

#[test]
fn unknown_incomplete_file_is_preserved_and_never_manifested() {
    let root = tempfile::tempdir().unwrap();
    let inputs = launch_inputs(root.path());
    let destination = root.path().join("unknown");
    fs::create_dir(&destination).unwrap();
    let sentinel = destination.join("keep.txt");
    fs::write(&sentinel, b"do not touch").unwrap();

    let error = export_hlae_plan(
        &plan(root.path().join("capture")),
        root.path(),
        "unknown",
        &inputs,
    )
    .unwrap_err();

    assert!(matches!(error, HlaeError::ArtifactBundleConflict { .. }));
    assert_eq!(fs::read(&sentinel).unwrap(), b"do not touch");
    assert!(!destination.join(HLAE_BUNDLE_MANIFEST_FILE).exists());
}

#[test]
fn drifted_incomplete_artifact_is_preserved_and_never_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let inputs = launch_inputs(root.path());
    let plan = plan(root.path().join("capture"));
    let destination = root.path().join("drifted");
    fs::create_dir(&destination).unwrap();
    let expected = expected_artifacts(&plan, root.path(), "drifted", &inputs);
    let drifted = &expected[0].path;
    fs::write(drifted, vec![b'x'; expected[0].contents.len()]).unwrap();

    let error = export_hlae_plan(&plan, root.path(), "drifted", &inputs).unwrap_err();

    assert!(matches!(error, HlaeError::ArtifactBundleConflict { .. }));
    assert_eq!(
        fs::read(drifted).unwrap(),
        vec![b'x'; expected[0].contents.len()]
    );
    assert!(!destination.join(HLAE_BUNDLE_MANIFEST_FILE).exists());
}

#[test]
fn concurrent_exports_publish_exactly_one_complete_bundle() {
    let root = Arc::new(tempfile::tempdir().unwrap());
    let inputs = Arc::new(launch_inputs(root.path()));
    let barrier = Arc::new(Barrier::new(2));
    let threads = (0..2)
        .map(|_| {
            let root = Arc::clone(&root);
            let inputs = Arc::clone(&inputs);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let plan = plan(root.path().join("capture"));
                barrier.wait();
                export_hlae_plan(&plan, root.path(), "shared", &inputs)
            })
        })
        .collect::<Vec<_>>();
    let results = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
    assert!(
        root.path()
            .join("shared")
            .join(HLAE_BUNDLE_MANIFEST_FILE)
            .is_file()
    );
}

#[test]
fn rejects_bundle_path_traversal() {
    let root = tempfile::tempdir().unwrap();
    let inputs = launch_inputs(root.path());
    assert!(
        export_hlae_plan(
            &plan(root.path().join("capture")),
            root.path(),
            "../escape",
            &inputs,
        )
        .is_err()
    );
}
