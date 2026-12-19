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

#[test]
#[ignore = "manual real replay render"]
fn render_real_mirage_alignment_frame() {
    use crate::replay_store::{
        NativeReplayData, NativeReplayStore, ReplayPlaybackControl, ReplayViewControl,
    };
    use std::sync::Arc;
    let cs2_root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let arpl = std::env::var_os("VIBE_ALIGNMENT_ARPL").expect("VIBE_ALIGNMENT_ARPL");
    let output = std::env::var_os("VIBE_ALIGNMENT_PNG").expect("VIBE_ALIGNMENT_PNG");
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
    engine.load_actor_pack(&store.load_native_actor_pack().expect("actor pack"));
    engine.create_viewport(DEFAULT_VIEWPORT_ID, None);
    let data = Arc::new(
        NativeReplayData::decode(&std::fs::read(arpl).expect("read ARPL")).expect("decode ARPL"),
    );
    let replay =
        Arc::new(NativeReplayStore::new(data, ReplaySupplements::default()).expect("replay store"));
    engine.load_replay_for(DEFAULT_VIEWPORT_ID, replay);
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
