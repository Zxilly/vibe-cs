use vibe_cs_domain::ReplayPlayer;

use super::*;

#[test]
fn free_camera_preserves_cuts_holds_and_capture_tail_without_replay() {
    let mut scene = simple_scene();
    scene.frames.clear();
    scene.style = HlaeCameraStyle::Free;
    let key = vibe_cs_domain::FreeCameraKey {
        tick: 110,
        x: 10.,
        y: 2.,
        z: 3.,
        pitch: 0.,
        yaw: 170.,
        roll: 0.,
        fov: 90.,
        interpolation: None,
    };
    scene.camera_keys = vec![key];
    let fixed = plan_camera_scene(&scene, Err(String::new())).unwrap();
    assert!(!fixed.adjusted);
    assert_eq!(fixed.shot.keyframes.len(), 2);
    assert!(
        fixed
            .samples
            .iter()
            .all(|sample| (sample.position.x - 10.).abs() < 1e-6)
    );
    scene.camera_keys.push(vibe_cs_domain::FreeCameraKey {
        tick: 130,
        x: 30.,
        yaw: -170.,
        fov: 70.,
        ..key
    });
    let plan = plan_camera_scene(&scene, Err(String::new())).unwrap();
    assert_eq!(
        plan.shot
            .keyframes
            .iter()
            .map(|k| k.tick)
            .collect::<Vec<_>>(),
        [100, 110, 130, 148]
    );
    let mut extended = plan.shot.clone();
    extended.end_tick += 8;
    let mut hold = extended.keyframes.last().unwrap().clone();
    hold.tick = extended.end_tick;
    extended.keyframes.push(hold);
    let poses = sample_camera_shot(&extended, 64., 64).unwrap();
    assert!((poses[20].fov - 80.).abs() < 1e-6);
    assert!((poses[20].position.x - 20.).abs() < 1e-6);
    assert!(poses[20].quaternion[3].abs() < 1e-6);
    assert_eq!(
        poses[..49],
        sample_camera_shot(&plan.shot, 64., 64).unwrap()
    );
    scene.start_tick = 120;
    let cut = plan_camera_scene(&scene, Err(String::new())).unwrap();
    assert!((cut.shot.keyframes[0].rotation.yaw.abs() - 180.).abs() < 1e-6);
    assert!((cut.shot.keyframes[0].fov - 80.).abs() < 1e-6);
}

#[test]
fn cubic_free_camera_produces_smooth_hlae_splines_for_two_and_four_keys() {
    use vibe_cs_domain::FreeCameraInterpolation;

    let mut scene = simple_scene();
    scene.frames.clear();
    scene.style = HlaeCameraStyle::Free;
    scene.start_tick = 100;
    scene.end_tick = 164;

    // Two authored cubic keys spanning 64 ticks densify to 4 knots so HLAE
    // compiles a valid C2 cubic/sCubic campath with zero endpoint velocity.
    let base = vibe_cs_domain::FreeCameraKey {
        tick: 100,
        x: 0.0,
        y: 0.0,
        z: 10.0,
        pitch: 0.0,
        yaw: 0.0,
        roll: 0.0,
        fov: 90.0,
        interpolation: Some(FreeCameraInterpolation::Cubic),
    };
    scene.camera_keys = vec![
        base,
        vibe_cs_domain::FreeCameraKey {
            tick: 164,
            x: 100.0,
            y: 40.0,
            z: 20.0,
            yaw: 90.0,
            fov: 70.0,
            ..base
        },
    ];
    let two_key_plan = plan_camera_scene(&scene, Err(String::new())).unwrap();
    assert_eq!(
        two_key_plan.shot.position_interpolation,
        PositionInterpolation::Cubic
    );
    assert_eq!(
        two_key_plan.shot.rotation_interpolation,
        RotationInterpolation::SphericalCubic
    );
    assert!(two_key_plan.shot.keyframes.len() >= 4);
    let two_key_samples = sample_camera_shot(&two_key_plan.shot, 64.0, 64).unwrap();
    // At t = 0.25 (tick 116), smoothstep is 3*(0.25)^2 - 2*(0.25)^3 = 0.15625,
    // which is strictly slower (eased in) than linear 0.25 (x = 25.0).
    let quarter = &two_key_samples[16];
    assert!(
        (quarter.position.x - 15.625).abs() < 0.2,
        "expected cubic ease-in near 15.625, got {}",
        quarter.position.x
    );
    // Midpoint t = 0.5 matches x = 50.0.
    let mid = &two_key_samples[32];
    assert!((mid.position.x - 50.0).abs() < 0.2);

    // Four authored cubic keys with a bend produce a C2 cubic curve distinct from linear.
    scene.camera_keys = vec![
        base,
        vibe_cs_domain::FreeCameraKey {
            tick: 120,
            x: 30.0,
            y: 50.0,
            z: 15.0,
            yaw: 30.0,
            fov: 85.0,
            ..base
        },
        vibe_cs_domain::FreeCameraKey {
            tick: 144,
            x: 75.0,
            y: 10.0,
            z: 25.0,
            yaw: 65.0,
            fov: 75.0,
            ..base
        },
        vibe_cs_domain::FreeCameraKey {
            tick: 164,
            x: 100.0,
            y: 40.0,
            z: 20.0,
            yaw: 90.0,
            fov: 70.0,
            ..base
        },
    ];
    let four_key_plan = plan_camera_scene(&scene, Err(String::new())).unwrap();
    assert_eq!(
        four_key_plan.shot.position_interpolation,
        PositionInterpolation::Cubic
    );
    assert_eq!(
        four_key_plan.shot.rotation_interpolation,
        RotationInterpolation::SphericalCubic
    );
    assert_eq!(four_key_plan.shot.keyframes.len(), 4);

    // Verify the compiled HLAE XML emits cubic / sCubic attributes cleanly.
    let compiled = vibe_cs_hlae::compile_hlae_plan(
        &vibe_cs_hlae::HlaePlan {
            mode: vibe_cs_hlae::HlaePlanMode::Preview,
            tick_rate: 64.0,
            demo_path: std::path::PathBuf::from("match.dem"),
            output_directory: std::env::temp_dir().join("vibe-cs-cubic-free-cam"),
            pre_roll_ticks: 32,
            capture: vibe_cs_hlae::CaptureSettings::default(),
            presentation: vibe_cs_hlae::HlaeScenePresentation::default(),
            shots: vec![four_key_plan.shot.clone()],
        },
        &std::env::temp_dir().join("vibe-cs-cubic-free-cam-artifacts"),
    )
    .expect("compile cubic free-camera HLAE plan");
    assert!(
        compiled.camera_paths[0]
            .contents
            .contains("positionInterp=\"cubic\" rotationInterp=\"sCubic\" fovInterp=\"cubic\"")
    );

    // Trimming into the middle of a cubic free-camera path evaluates the cubic
    // spline at the cut boundaries cleanly.
    scene.start_tick = 110;
    scene.end_tick = 154;
    let trimmed = plan_camera_scene(&scene, Err(String::new())).unwrap();
    assert_eq!(
        trimmed.shot.position_interpolation,
        PositionInterpolation::Cubic
    );
    assert_eq!(trimmed.shot.keyframes.first().unwrap().tick, 110);
    assert_eq!(trimmed.shot.keyframes.last().unwrap().tick, 154);
    assert_eq!(trimmed.shot.keyframes.len(), 4);
}

fn simple_scene() -> CameraScene {
    CameraScene {
        id: "test".to_owned(),
        map_name: "synthetic".to_owned(),
        player_id: "target".to_owned(),
        start_tick: 100,
        end_tick: 148,
        tick_rate: 64.0,
        style: HlaeCameraStyle::Flyby,
        camera_keys: Vec::new(),
        aspect_ratio: 16.0 / 9.0,
        frames: [100, 116, 132, 148]
            .into_iter()
            .map(|tick| ReplayFrame {
                tick,
                players: vec![ReplayPlayer {
                    id: "target".to_owned(),
                    name: "Target".to_owned(),
                    team: "T".to_owned(),
                    position: [0.0, 0.0, 0.0],
                    yaw: 0.0,
                    pitch: 0.0,
                    alive: true,
                    health: 100,
                    armor: 0,
                    weapon: String::new(),
                    input: None,
                    side: Some(vibe_cs_domain::ReplaySide::T),
                    character: None,
                    duck: 0.0,
                    weapon_item: None,
                    weapon_paint: None,
                    pose: None,
                    view: None,
                    motion: None,
                    inventory: None,
                }],
                projectiles: vec![],
                weapon_fires: Vec::new(),
                bomb: None,
            })
            .collect(),
    }
}

#[test]
#[allow(clippy::cast_possible_truncation)]
fn correction_escapes_an_initial_solid_interior_without_a_prior_crossing() {
    let scene = simple_scene();
    let initial = plan_camera_scene(&scene, Err("probe".to_owned())).unwrap();
    let origin = initial.samples[0].position;
    let vertices = (0..8)
        .map(|corner| {
            [
                origin.x as f32 + if corner & 1 == 0 { -32.0 } else { 32.0 },
                origin.y as f32 + if corner & 2 == 0 { -32.0 } else { 32.0 },
                origin.z as f32 + if corner & 4 == 0 { -32.0 } else { 32.0 },
            ]
        })
        .collect();
    let map = crate::CameraGeometry::new(vibe_cs_source_assets::MapGeometry {
        vertices,
        triangles: vec![
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
        ],
        convex_solids: vec![(0..8).collect()],
        ..vibe_cs_source_assets::MapGeometry::default()
    })
    .unwrap();
    let corrected = plan_camera_scene(&scene, Ok(&map)).unwrap();
    assert!(corrected.original_diagnostics[0].inside_solid);
    assert!(!corrected.original_diagnostics[0].near_wall);
    assert!(!corrected.original_diagnostics[0].crossed_surface);
    assert!(corrected.adjusted);
    assert!(corrected.diagnostics.iter().all(|pose| !pose.inside_solid));
    assert!(
        corrected
            .inspection()
            .original_issues
            .iter()
            .any(|issue| issue.kind == vibe_cs_application::CameraIssueKind::InsideSolid)
    );
}

#[test]
fn correction_is_deterministic_and_preview_samples_belong_to_the_selected_recording_shot() {
    let geometry = crate::CameraGeometry::new(vibe_cs_source_assets::MapGeometry {
        vertices: vec![
            [-1024.0, -1024.0, 0.0],
            [1024.0, -1024.0, 0.0],
            [1024.0, 1024.0, 0.0],
            [-1024.0, 1024.0, 0.0],
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
        ..vibe_cs_source_assets::MapGeometry::default()
    })
    .unwrap();
    let scene = simple_scene();
    let planned = plan_camera_scene(&scene, Ok(&geometry)).unwrap();
    assert_eq!(planned, plan_camera_scene(&scene, Ok(&geometry)).unwrap());
    assert!(
        diagnostic_score(&planned.diagnostics) < diagnostic_score(&planned.original_diagnostics)
    );
    assert!(planned.adjusted);
    assert_eq!(
        planned.samples,
        sample_camera_shot(&planned.shot, scene.tick_rate, CAMERA_PREVIEW_FPS).unwrap()
    );
    if let Ok(path) = std::env::var("VIBE_CAMERA_SYNTHETIC_FIXTURE_OUTPUT") {
        let preview = vibe_cs_application::CameraPreview {
            replay: vibe_cs_application::CameraReplaySource {
                demo_id: uuid::Uuid::nil(),
                producer_run_id: uuid::Uuid::nil(),
            },
            map_name: scene.map_name.clone(),
            player_id: scene.player_id.clone(),
            start_tick: scene.start_tick,
            end_tick: scene.end_tick,
            tick_rate: scene.tick_rate,
            aspect_ratio: scene.aspect_ratio,
            capture_fps: 60,
            pov: None,
            plan: Some(planned.clone()),
        };
        let fixture = serde_json::to_string_pretty(&serde_json::json!({
            "preview": preview, "inspection": planned.inspection(),
        }))
        .unwrap();
        std::fs::write(
            path,
            format!("// Generated by the Rust camera planner; see README.md.\nimport type {{ CameraPreview, CameraInspection }} from '../../shared/desktop/dto';\n\nexport default {fixture} satisfies {{ preview: CameraPreview; inspection: CameraInspection }};\n"),
        )
        .unwrap();
    }
    let without_map = plan_camera_scene(&scene, Err("CS2 not installed".to_owned())).unwrap();
    assert!(!without_map.adjusted);
    assert_eq!(
        without_map.geometry_unavailable.as_deref(),
        Some("CS2 not installed")
    );
    assert_eq!(
        without_map.diagnostics,
        [] as [vibe_cs_application::CameraPoseDiagnostic; 0]
    );
    assert_eq!(
        without_map.shot,
        build_shot(&scene, scene.style, 1.0, false).unwrap()
    );
}

#[test]
fn all_planning_callers_require_four_observed_camera_positions() {
    let mut scene = simple_scene();
    scene.frames.pop();
    assert!(
        plan_camera_scene(&scene, Err("no map".to_owned()))
            .unwrap_err()
            .to_string()
            .contains("four spatial")
    );
}

#[test]
#[ignore = "requires VIBE_DENSE_REPLAY_JSON and VIBE_MAP_GEOMETRY"]
fn real_major_camera_planning_repairs_flyby_and_crane() {
    let replay: vibe_cs_domain::ReplayArtifact = serde_json::from_slice(
        &std::fs::read(std::env::var("VIBE_DENSE_REPLAY_JSON").unwrap()).unwrap(),
    )
    .unwrap();
    let map = crate::CameraGeometry::new(
        vibe_cs_source_assets::decode_map_geometry(
            &std::fs::read(std::env::var("VIBE_MAP_GEOMETRY").unwrap()).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let player_id = replay
        .frames
        .iter()
        .flat_map(|frame| &frame.players)
        .find(|player| player.name == "FalleN")
        .unwrap()
        .id
        .clone();
    let mut results = Vec::new();
    for style in [HlaeCameraStyle::Flyby, HlaeCameraStyle::Crane] {
        let scene = CameraScene {
            id: format!("real_{style:?}"),
            map_name: "de_mirage".to_owned(),
            frames: replay.frames.clone(),
            player_id: player_id.clone(),
            start_tick: 160_800,
            end_tick: 161_310,
            tick_rate: replay.fidelity.tick_rate,
            style,
            camera_keys: Vec::new(),
            aspect_ratio: 16.0 / 9.0,
        };
        let planned = plan_camera_scene(&scene, Ok(&map)).unwrap();
        let original = diagnostic_score(&planned.original_diagnostics);
        let corrected = diagnostic_score(&planned.diagnostics);
        eprintln!(
            "real {style:?}: original={original:?}, corrected={corrected:?}, effective={:?}",
            planned.effective_style
        );
        assert!(planned.adjusted);
        assert!(corrected < original);
        assert_eq!(
            corrected,
            (0, 0, 0, 0, 0),
            "real corrected shot must pass all sampled geometric checks"
        );
        results.push(planned);
    }
    if let Ok(path) = std::env::var("VIBE_CAMERA_CORRECTIONS_OUTPUT") {
        std::fs::write(path, serde_json::to_vec_pretty(&results).unwrap()).unwrap();
    }
}

#[test]
#[ignore = "requires VIBE_DENSE_REPLAY_JSON from the real Major M1 extraction"]
fn real_major_flyby_and_crane_use_the_hlae_camera_sampler() {
    use vibe_cs_hlae::{
        CameraShot, PositionInterpolation, RotationInterpolation, sample_camera_shot,
    };
    let replay: vibe_cs_domain::ReplayArtifact = serde_json::from_slice(
        &std::fs::read(std::env::var("VIBE_DENSE_REPLAY_JSON").unwrap()).unwrap(),
    )
    .unwrap();
    let start_tick = 160_800;
    let end_tick = 161_310;
    let candidates = replay
        .frames
        .iter()
        .filter(|frame| (start_tick..=end_tick).contains(&frame.tick))
        .filter_map(|frame| {
            frame
                .players
                .iter()
                .find(|player| player.name == "FalleN")
                .map(|player| (frame.tick, (player, frame)))
        })
        .collect::<Vec<_>>();
    let selected = sample_four_frames(&candidates).unwrap();
    let ticks = [start_tick, start_tick + 170, start_tick + 340, end_tick];
    let mut output = Vec::new();
    for style in [HlaeCameraStyle::Flyby, HlaeCameraStyle::Crane] {
        let shot = CameraShot {
            id: format!("real_{style:?}"),
            start_tick,
            end_tick,
            position_interpolation: PositionInterpolation::Cubic,
            rotation_interpolation: RotationInterpolation::SphericalCubic,
            keyframes: selected
                .iter()
                .zip(ticks)
                .enumerate()
                .map(|(index, ((_, (player, frame)), tick))| {
                    camera_keyframe_for_scene(
                        tick,
                        player,
                        selected[0].1.0,
                        style,
                        index,
                        engagement_focus(frame, player),
                    )
                })
                .collect(),
        };
        let samples = sample_camera_shot(&shot, replay.fidelity.tick_rate, 30).unwrap();
        assert_eq!(samples.len(), 241);
        assert!(
            samples
                .iter()
                .all(|sample| sample.quaternion.iter().all(|value| value.is_finite()))
        );
        assert!(samples.iter().all(|sample| sample.position.x.is_finite()
            && sample.position.y.is_finite()
            && sample.position.z.is_finite()));
        eprintln!(
            "real {:?}: {} samples, first={:?}, last={:?}",
            style,
            samples.len(),
            samples.first().unwrap().position,
            samples.last().unwrap().position
        );
        output.push(serde_json::json!({ "shot": shot, "samples": samples }));
    }
    if let Ok(path) = std::env::var("VIBE_CAMERA_PROBE_OUTPUT") {
        std::fs::write(path, serde_json::to_vec(&output).unwrap()).unwrap();
    }
}
