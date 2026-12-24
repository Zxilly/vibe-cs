use super::*;

#[test]
#[ignore = "requires VIBE_CS2_INSTALL, Mirage and a headless GPU"]
fn installed_mirage_agent_capsules_darken_the_floor() {
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    let sources = store.map_scene_sources("de_mirage").unwrap();
    let mut scene = load_native_map_scene(&sources).unwrap();
    scene.lighting.exposure_params.enabled = false;
    let mut engine = NativeSceneEngine::new_headless(None).unwrap();
    engine.load_map_scene("de_mirage".to_owned(), &scene);
    drop(scene);
    engine.load_actor_pack(&store.load_native_actor_pack().unwrap());
    // Mirage info_player_terrorist (compile_source_id 23), looking at the hull origin.
    let position = engine.ground_below_source([1376., -304., -144.]);
    let target = camera::source_to_world(position);
    engine.set_snapshot(SceneFrameSnapshot {
        tick: 1200.,
        tick_rate: 64.,
        round_number: Some(1),
        mode: Some(CameraMode::Free),
        show_players: true,
        players: vec![RenderPlayerState {
            id: "phoenix".to_owned(),
            team: "T".to_owned(),
            alive: true,
            position,
            yaw: 227.,
            weapon_item_def: Some(7),
            ..Default::default()
        }],
        ..Default::default()
    });
    engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
        eye: target + Vec3::new(-64., 54., 64.),
        target,
        up: Vec3::Y,
        fov_y_deg: 52.,
    });
    engine.set_quality_for(
        DEFAULT_VIEWPORT_ID,
        RenderQuality {
            bloom_enabled: false,
            cmaa2_enabled: false,
            ..RenderQuality::default()
        },
    );

    let mut capsules = Vec::new();
    let mut toggle = |engine: &mut NativeSceneEngine| {
        std::mem::swap(
            &mut engine.default_t_agent.as_mut().unwrap().ao_capsules,
            &mut capsules,
        );
    };
    let render = |engine: &mut NativeSceneEngine| {
        let packet = engine.render_frame_packet(640, 360, 0.);
        assert_eq!(packet.len(), 8 + 640 * 360 * 4);
        // Floor immediately in front of the boots, below the projected origin (320,180).
        let rows = packet[8..].as_chunks::<{ 640 * 4 }>().0;
        rows[204..236]
            .iter()
            .flat_map(|row| row[272 * 4..368 * 4].as_chunks::<4>().0)
            .map(|&[r, g, b, _]| {
                0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)
            })
            .collect::<Vec<_>>()
    };
    toggle(&mut engine);
    let _ = render(&mut engine);
    let off = render(&mut engine);
    toggle(&mut engine);
    let on = render(&mut engine);
    toggle(&mut engine);
    let repeat = render(&mut engine);
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let darker = off.iter().zip(&on).filter(|(a, b)| a > b).count();
    println!(
        "Mirage {position:?}: off={} on={} repeat={} darker={darker}/{}",
        mean(&off),
        mean(&on),
        mean(&repeat),
        off.len()
    );
    assert!(off == repeat, "floor changed between control frames");
    assert!(mean(&on) < mean(&off));
}

pub(super) fn mirage_replay() -> (NativeSceneEngine, f64) {
    use crate::replay_store::{NativeReplayData, NativeReplayStore};
    use std::sync::Arc;

    let arpl = std::env::var_os("VIBE_ALIGNMENT_ARPL").expect("VIBE_ALIGNMENT_ARPL");
    let data =
        NativeReplayData::decode(&std::fs::read(arpl).expect("read ARPL")).expect("decode ARPL");
    // Full-match renders need the same round ranges as the desktop viewport.
    // Otherwise drops, decals and death events accumulate across all rounds.
    let supplements = std::env::var_os("VIBE_ALIGNMENT_SUPPLEMENTS")
        .map(|path| {
            serde_json::from_slice::<ReplaySupplements>(&std::fs::read(path).expect("read rounds"))
                .expect("decode rounds")
        })
        .unwrap_or_default();
    let replay =
        Arc::new(NativeReplayStore::new(Arc::new(data), supplements).expect("replay store"));
    let rate = replay.tick_rate();
    let cs2_root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let store = Arc::new(Cs2AssetStore::open(cs2_root).expect("open CS2 store"));
    let scene = load_native_map_scene(
        &store
            .map_scene_sources("de_mirage")
            .expect("mirage sources"),
    )
    .expect("load de_mirage");
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless engine");
    engine.set_asset_store(Arc::clone(&store));
    engine.load_map_scene("de_mirage".to_owned(), &scene);
    drop(scene);
    engine.load_actor_pack(&store.load_native_actor_pack().expect("actor pack"));
    // Use the same VPK sheets, smoke volumes and particle profiles as the desktop viewport.
    engine.load_utility_sprites(Arc::new(
        store
            .load_native_utility_sprites()
            .expect("utility sprites"),
    ));
    // Match r_fullscreen_gamma from the reference take, as the desktop viewport does.
    let gamma = std::env::var("VIBE_ALIGNMENT_GAMMA")
        .ok()
        .map(|value| value.parse::<f32>().expect("reference gamma"));
    engine.create_viewport(DEFAULT_VIEWPORT_ID, gamma);
    engine.load_replay_for(DEFAULT_VIEWPORT_ID, replay);
    (engine, rate)
}

#[test]
#[ignore = "manual real replay render"]
fn render_real_mirage_alignment_frame() {
    use crate::replay_store::{ReplayPlaybackControl, ReplayViewControl};

    let output = std::env::var_os("VIBE_ALIGNMENT_PNG").expect("VIBE_ALIGNMENT_PNG");
    let (mut engine, _) = mirage_replay();
    engine.set_replay_control_for(
        DEFAULT_VIEWPORT_ID,
        ReplayPlaybackControl {
            tick: 160_770.0,
            playing: false,
            rate: 1.0,
            seek_revision: 1,
            view: ReplayViewControl {
                mode: Some(CameraMode::Pov),
                selected_player_id: Some("76561198134401925".to_owned()),
                show_players: true,
                show_utilities: true,
                show_bomb: true,
                ..ReplayViewControl::default()
            },
        },
    );
    engine
        .render_headless_png(1280, 720, std::path::Path::new(&output))
        .expect("render PNG");
}

#[test]
#[ignore = "manual real replay render video"]
fn render_real_mirage_alignment_video() {
    use crate::replay_store::{ReplayPlaybackControl, ReplayShot, ReplayViewControl};

    let output = PathBuf::from(
        std::env::var_os("VIBE_ALIGNMENT_VIDEO_DIR").expect("VIBE_ALIGNMENT_VIDEO_DIR"),
    );
    let start_tick = std::env::var("VIBE_ALIGNMENT_START_TICK")
        .expect("VIBE_ALIGNMENT_START_TICK")
        .parse::<u64>()
        .expect("start tick");
    let fps = std::env::var("VIBE_ALIGNMENT_FPS")
        .unwrap_or_else(|_| "30".to_owned())
        .parse::<u32>()
        .expect("FPS");
    let frames = std::env::var("VIBE_ALIGNMENT_FRAMES")
        .unwrap_or_else(|_| "150".to_owned())
        .parse::<u32>()
        .expect("frames");
    assert!(fps > 0 && frames > 0);
    let samples = std::env::var_os("VIBE_ALIGNMENT_TIMES").map(|path| {
        serde_json::from_slice::<Vec<crate::scene::ReplayCameraPose>>(
            &std::fs::read(path).expect("read reference times"),
        )
        .expect("decode reference samples")
    });
    if let Some(track) = &samples {
        assert_eq!(track.len(), frames as usize);
    }
    let view = ReplayViewControl {
        mode: Some(CameraMode::Pov),
        selected_player_id: Some(
            std::env::var("VIBE_ALIGNMENT_PLAYER_ID").expect("VIBE_ALIGNMENT_PLAYER_ID"),
        ),
        show_players: true,
        show_utilities: true,
        show_bomb: true,
        shot: Some(ReplayShot {
            start_tick,
            fps,
            pov: None,
        }),
        ..ReplayViewControl::default()
    };
    let (mut engine, rate) = mirage_replay();
    let use_reference_camera = std::env::var_os("VIBE_ALIGNMENT_CAM").is_some();
    let started = std::time::Instant::now();
    engine
        .render_headless_png_sequence(1280, 720, &output, frames, |engine, index| {
            let mut view = view.clone();
            let mut tick = start_tick as f64 + f64::from(index) * rate / f64::from(fps);
            if let Some(track) = &samples {
                let pose = track[index as usize];
                tick = pose.tick;
                if use_reference_camera {
                    view.live_pose = Some(pose);
                }
            }
            engine.set_replay_control_for(
                DEFAULT_VIEWPORT_ID,
                ReplayPlaybackControl {
                    tick,
                    playing: false,
                    rate: 1.0,
                    // Forward stepping is one continuous take. Seeking every frame resets VFX history.
                    seek_revision: 1,
                    view,
                },
            );
        })
        .expect("render video frames");
    eprintln!(
        "Rendered {frames} frames in {:.3}s",
        started.elapsed().as_secs_f64()
    );
}
