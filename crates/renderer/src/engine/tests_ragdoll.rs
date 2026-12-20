use std::{collections::BTreeMap, sync::Arc, time::Instant};

use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    Cs2AssetStore, NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeKitSkeleton,
    NativeMotion, NativePoseClass, load_native_map_scene,
};

use crate::{
    actor_cosmetics_gpu::GpuCosmeticModel,
    animation_rig::{AnimRig, SOURCE_TO_WORLD_MAT},
    camera::{CameraMode, source_to_world},
    decals_gpu::{CollisionTriangle, SurfaceMaterialKind, WorldCollisionBvh},
    engine::{
        NativeSceneEngine,
        types::{DEFAULT_VIEWPORT_ID, compute_aperture_rect, hash_u64},
    },
    ragdoll::{RAGDOLL_BONE_NAMES, RAGDOLL_SECONDS, node},
    scene::{
        RenderCombatEvent, RenderPlayerState, SceneFrameSnapshot, active_pov_player, is_pov_mode,
    },
};

const DEATH: f64 = 256.0;
const RATE: f64 = 64.0;
const LAUNCH: [f32; 3] = [50.0, -70.0, 20.0];

fn kill() -> RenderCombatEvent {
    serde_json::from_value(serde_json::json!({
        "kind": "kill", "tick": DEATH, "victimId": "victim", "attackerId": "killer",
        "hitgroup": 1, "ragdollForce": [0.0, -30000.0, 0.0], "forceBone": 7,
        "ragdollVelocity": [30.0, 0.0, 0.0], "deathYaw": 15.0,
        "attackerPosition": [0.0, 50.0, 20.0], "impactPosition": [50.0, -70.0, 70.0]
    }))
    .unwrap()
}

fn victim() -> RenderPlayerState {
    RenderPlayerState {
        id: "victim".into(),
        team: "CT".into(),
        character_def: Some(5012),
        position: LAUNCH,
        health: 100,
        alive: true,
        duck: 1.0,
        on_ground: true,
        ..Default::default()
    }
}

fn frame(tick: f64, victim: Option<RenderPlayerState>) -> SceneFrameSnapshot {
    SceneFrameSnapshot {
        tick,
        tick_rate: RATE,
        round_number: Some(1),
        mode: Some(CameraMode::Pov),
        selected_player_id: Some("victim".into()),
        show_players: true,
        players: victim
            .into_iter()
            .chain([RenderPlayerState {
                id: "killer".into(),
                team: "T".into(),
                position: [0.0, 50.0, 20.0],
                health: 100,
                alive: true,
                ..Default::default()
            }])
            .collect(),
        ..Default::default()
    }
}

fn rendered_victim(snapshot: &SceneFrameSnapshot) -> &RenderPlayerState {
    snapshot
        .render_players()
        .find(|p| p.id == "victim")
        .unwrap()
}

fn rig() -> AnimRig {
    let bind: Vec<_> = [
        [0.0, 0.0, 38.0],
        [0.0, 0.0, 50.0],
        [0.0, 0.0, 60.0],
        [0.0, 0.0, 67.0],
        [0.0, 9.0, 58.0],
        [0.0, 20.0, 48.0],
        [0.0, 28.0, 38.0],
        [0.0, -9.0, 58.0],
        [0.0, -20.0, 48.0],
        [0.0, -28.0, 38.0],
        [0.0, 5.5, 36.0],
        [0.0, 6.0, 19.0],
        [0.0, 6.0, 4.5],
        [0.0, -5.5, 36.0],
        [0.0, -6.0, 19.0],
        [0.0, -6.0, 4.5],
    ]
    .into_iter()
    .map(|translation| NativeBoneTransform {
        translation,
        ..NativeBoneTransform::IDENTITY
    })
    .collect();
    let clips = [NativeMotion::Idle, NativeMotion::IdleCrouch]
        .into_iter()
        .map(|motion| {
            let mut pose = bind.clone();
            if motion == NativeMotion::IdleCrouch {
                pose[node::PELVIS].translation[2] -= 8.0;
            }
            NativeClassClip {
                name: format!("{motion:?}"),
                class: NativePoseClass::Knife,
                motion,
                direction: None,
                duration: 1.0,
                fps: 30.0,
                speed: None,
                frames: vec![pose],
                secondary: Vec::new(),
                events: Vec::new(),
            }
        })
        .collect();
    AnimRig::from_kit(NativeAnimationKit {
        skeletons: vec![NativeKitSkeleton {
            path: "worldmodel.vnmskel".into(),
            names: RAGDOLL_BONE_NAMES.into_iter().map(str::to_owned).collect(),
            parents: vec![None; bind.len()],
            bind,
            secondary_mounts: BTreeMap::new(),
        }],
        class_clips: clips,
        deltas: Vec::new(),
        action_clips: BTreeMap::new(),
        weapons: Vec::new(),
        transition_durations: <_>::default(),
    })
    .unwrap()
}

#[test]
fn ragdoll_renders_during_pov_deathcam_and_persists_after_victim_leaves_snapshot() {
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless GPU");
    let viewport = DEFAULT_VIEWPORT_ID;
    engine.anim_rig = Some(Arc::new(rig()));
    let mut model = super::viewmodel_fixture(90.0, 96);
    model.bones[0].name = "pelvis".into();
    engine.default_ct_agent = Some(GpuCosmeticModel::upload(
        &engine.gpu,
        &engine.pipelines.actor_pbr,
        &model,
        false,
    ));
    let agent_key = hash_u64(&("agent", "victim"));
    let submit = |engine: &mut NativeSceneEngine, snap| {
        engine.set_snapshot(snap);
        let session = engine.session(viewport).unwrap();
        let snapshot = session.snapshot.clone();
        let mode = session.camera.mode;
        let output = engine.prepare_actors_stage(viewport, &snapshot, mode);
        let palette = output
            .queued_draws
            .iter()
            .find(|draw| draw.entity_key == agent_key)
            .map(|draw| engine.actor_bones_scratch[draw.base_slot as usize]);
        engine.actor_prep = output;
        palette
    };

    assert!(submit(&mut engine, frame(DEATH - 1.0, Some(victim()))).is_none());
    let (live_local, body_yaw) = engine
        .session(viewport)
        .unwrap()
        .anim_manager
        .last_live_pose("victim")
        .unwrap();
    let live_pelvis = live_local[node::PELVIS].translation;
    assert_ne!(body_yaw, 15.0);
    let mut lethal = frame(DEATH, Some(victim()));
    lethal.players[0].position = [5000.0; 3];
    lethal.players[0].character_def = None;
    lethal.events.push(kill());
    let launch_palette = submit(&mut engine, lethal).expect("victim draws at kill tick");
    let session = engine.session(viewport).unwrap();
    let death = &session.camera.recorded_deaths.players["victim"];
    let corpse = session.camera.ragdoll_manager.get("victim").unwrap();
    assert_eq!(death.tick, DEATH);
    assert_eq!(corpse.death_tick, DEATH);
    assert_eq!(corpse.origin, LAUNCH);
    assert_eq!(corpse.yaw_deg, body_yaw);
    assert_eq!(corpse.launch_local[node::PELVIS].translation, live_pelvis);
    assert_eq!(rendered_victim(&session.snapshot).character_def, Some(5012));
    assert!(!rendered_victim(&session.snapshot).alive);
    assert!(session.camera.eye_override.is_some());

    let still_alive = frame(DEATH + 8.0, Some(victim()));
    assert!(submit(&mut engine, still_alive).is_some());
    let session = engine.session(viewport).unwrap();
    assert_eq!(session.camera.recorded_deaths.players["victim"].tick, DEATH);
    assert!(!rendered_victim(&session.snapshot).alive);

    // The short combat event expired and the victim has left the player list.
    assert!(submit(&mut engine, frame(DEATH + RATE, None)).is_some());
    let session = engine.session(viewport).unwrap();
    let snap = session.snapshot.clone();
    assert!(snap.deathcam().is_some());
    assert!(active_pov_player(CameraMode::Pov, &snap).is_none());
    let camera = session.camera.matrices(1.0);
    let target = session.camera.eye_override.unwrap().target;
    let corpse = session.camera.ragdoll_manager.get("victim").unwrap();
    assert_eq!(
        target,
        source_to_world(corpse.trajectory.sample(1.0)[node::CHEST])
    );

    engine.sessions.get_mut(viewport).unwrap().viewmodel.visible = true;
    let vm = engine.prepare_viewmodel_stage(
        viewport,
        &snap,
        CameraMode::Pov,
        is_pov_mode(CameraMode::Pov, &snap),
        &camera,
        compute_aperture_rect(CameraMode::Pov, 96, 96, None),
        &engine.extract_map_lighting(),
        0.0,
        0.0,
    );
    assert!(vm.pov_arms_ref.is_none() && vm.pov_wpn_ref.is_none());
    assert!(!engine.session(viewport).unwrap().viewmodel.visible);

    let settled = submit(&mut engine, frame(DEATH + RATE * 3.0, None)).unwrap();
    assert_ne!(settled, launch_palette);
    assert_eq!(
        settled,
        submit(
            &mut engine,
            frame(DEATH + RATE * f64::from(RAGDOLL_SECONDS), None)
        )
        .unwrap()
    );
    assert_eq!(
        settled,
        submit(&mut engine, frame(DEATH + RATE * 20.0, None)).unwrap()
    );
    let snap = &engine.session(viewport).unwrap().snapshot;
    assert_eq!(
        active_pov_player(CameraMode::Pov, snap).unwrap().id,
        "killer"
    );

    assert!(submit(&mut engine, frame(DEATH - 2.0, Some(victim()))).is_none());
    let session = engine.session(viewport).unwrap();
    assert!(session.camera.recorded_deaths.players.is_empty());
    assert!(session.camera.ragdoll_manager.is_empty());

    let mut direct_seek = frame(DEATH + RATE * 3.0, None);
    let mut event = kill();
    if let RenderCombatEvent::Kill { ragdoll_origin, .. } = &mut event {
        *ragdoll_origin = Some(LAUNCH);
    }
    direct_seek.round_decal_events.push(event);
    // Simulate a sampled dead pawn already moved away from the recorded origin.
    direct_seek.players.push(RenderPlayerState {
        position: [5000.0; 3],
        alive: false,
        health: 0,
        ..victim()
    });
    let direct_palette = submit(&mut engine, direct_seek).expect("corpse on direct seek");
    let session = engine.session(viewport).unwrap();
    let corpse = session.camera.ragdoll_manager.get("victim").unwrap();
    assert_eq!(corpse.death_tick, DEATH);
    assert_eq!(corpse.origin, LAUNCH);
    let rig = engine.anim_rig.as_ref().unwrap();
    let settled_pelvis = corpse.evaluate_skeleton(&rig.world_skeleton().parents, 3.0)[node::PELVIS];
    let expected_palette = Mat4::from_translation(source_to_world(corpse.origin))
        * Mat4::from_rotation_y(corpse.yaw_deg.to_radians())
        * SOURCE_TO_WORLD_MAT
        * settled_pelvis;
    assert!(Mat4::from_cols_array_2d(&direct_palette).abs_diff_eq(expected_palette, 1e-5));

    let mut next_round = frame(DEATH + RATE * 4.0, None);
    next_round.round_number = Some(2);
    next_round.events.push(kill());
    assert!(submit(&mut engine, next_round).is_none());
    let session = engine.session(viewport).unwrap();
    assert!(session.camera.recorded_deaths.players.is_empty());
    assert!(session.camera.ragdoll_manager.is_empty());
}

#[test]
fn follow_deathcam_ends_on_respawn_and_replayed_kill_stays_retired() {
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless GPU");
    let follow = |tick, player| SceneFrameSnapshot {
        mode: Some(CameraMode::Follow),
        selected_player_id: None,
        ..frame(tick, player)
    };
    engine.set_snapshot(follow(DEATH - 1.0, Some(victim())));
    let mut lethal = follow(DEATH, Some(victim()));
    lethal.events.push(kill());
    engine.set_snapshot(lethal);
    assert!(
        engine
            .session(DEFAULT_VIEWPORT_ID)
            .unwrap()
            .snapshot
            .deathcam()
            .is_some()
    );
    let mut respawn = follow(DEATH + RATE * 2.25, Some(victim()));
    respawn.round_decal_events.push(kill());
    engine.set_snapshot(respawn.clone());
    engine.set_snapshot(respawn);
    let session = engine.session(DEFAULT_VIEWPORT_ID).unwrap();
    assert!(session.snapshot.deathcam().is_none());
    assert!(session.camera.recorded_deaths.players.is_empty());
    assert!(rendered_victim(&session.snapshot).alive);
    assert_eq!(session.camera.followed_player_id.as_deref(), Some("victim"));
}

#[test]
fn deathcam_pulls_inside_bvh_walls_and_ceilings_on_snapshot_ingest() {
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless GPU");
    let eye = |engine: &mut NativeSceneEngine| {
        engine.set_snapshot(frame(DEATH - 1.0, Some(victim())));
        let mut lethal = frame(DEATH, Some(victim()));
        lethal.events.push(kill());
        engine.set_snapshot(lethal);
        engine.set_snapshot(frame(DEATH + RATE, None));
        engine
            .session(DEFAULT_VIEWPORT_ID)
            .unwrap()
            .camera
            .eye_override
            .unwrap()
    };
    let open = eye(&mut engine);
    let hit_point = open.target.lerp(open.eye, 0.5);
    let toward_eye = (open.eye - open.target).normalize();
    for normal in [Vec3::Z, Vec3::Y] {
        let u = 200.0 * Vec3::X;
        let v = 200.0 * normal.cross(Vec3::X);
        let bvh = WorldCollisionBvh::from_triangles(vec![CollisionTriangle {
            a: hit_point - u - v,
            b: hit_point + u - v,
            c: hit_point + v,
            normal,
            two_sided: true,
            material: SurfaceMaterialKind::Concrete,
        }]);
        engine
            .session_mut(DEFAULT_VIEWPORT_ID)
            .round_decals
            .collision = Some(bvh.clone());
        let clipped = eye(&mut engine);
        assert!(clipped.eye.abs_diff_eq(hit_point - 12.0 * toward_eye, 1e-4));
        assert!(clipped.target.abs_diff_eq(open.target, 1e-4));
        assert!(bvh.segment_cast(clipped.target, clipped.eye).is_none());
    }
    engine.unload_map();
    assert!(eye(&mut engine).eye.abs_diff_eq(open.eye, 1e-4));
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and a headless GPU"]
fn ragdoll_bakes_both_native_teams_on_real_inferno() {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let store = Cs2AssetStore::open(root).unwrap();
    let sources = store.map_scene_sources("de_inferno").unwrap();
    let scene = load_native_map_scene(&sources).unwrap();
    let pack = store.load_native_actor_pack().unwrap();
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless GPU");
    engine.load_map_scene("de_inferno".to_owned(), &scene);
    engine.load_actor_pack(&pack);
    let viewport = DEFAULT_VIEWPORT_ID;
    assert!(
        !engine
            .session_mut(viewport)
            .round_decals
            .collision
            .as_ref()
            .unwrap()
            .is_empty()
    );

    for (round, team, model, site) in [
        (1, "CT", &pack.ct_agent, [2040.0, 260.0, 160.0]),
        (2, "T", &pack.t_agent, [2060.0, 115.0, 148.0]),
    ] {
        let physics = if team == "CT" {
            &engine.ct_ragdoll_physics
        } else {
            &engine.t_ragdoll_physics
        };
        let physics = physics
            .as_ref()
            .expect("installed VPhys binds to the animation kit");
        assert_eq!(
            (
                physics.bodies.len(),
                physics.joints.len(),
                physics.disabled_collision_pairs.len()
            ),
            (15, 14, 14)
        );
        let body_bones: Vec<_> = physics.bodies.iter().map(|body| body.bone).collect();
        let position = engine.ground_below_source(site);
        let mut player = victim();
        player.position = position;
        player.team = team.to_owned();
        player.character_def = None;
        engine.set_snapshot(SceneFrameSnapshot {
            round_number: Some(round),
            ..frame(DEATH - 1.0, Some(player.clone()))
        });
        let mut dead = frame(DEATH + 32.0, Some(player));
        dead.round_number = Some(round);
        let mut event = kill();
        if let RenderCombatEvent::Kill {
            ragdoll_origin,
            impact_position,
            attacker_position,
            ragdoll_velocity,
            ..
        } = &mut event
        {
            *ragdoll_origin = Some(position);
            *impact_position = None;
            *attacker_position = None;
            *ragdoll_velocity = Some([0.0; 3]);
        }
        dead.events.push(event);
        engine.set_snapshot(dead);
        let snapshot = Arc::clone(&engine.session(viewport).unwrap().snapshot);
        let start = Instant::now();
        let output = engine.prepare_actors_stage(viewport, &snapshot, CameraMode::Pov);
        let bake_stage_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert!(
            output
                .queued_draws
                .iter()
                .any(|draw| draw.entity_key == hash_u64(&("agent", "victim")))
        );
        engine.actor_prep = output;

        let rig = engine.anim_rig.as_ref().unwrap();
        let corpse = engine
            .session(viewport)
            .unwrap()
            .camera
            .ragdoll_manager
            .get("victim")
            .unwrap();
        let mut launch = body_bones
            .into_iter()
            .map(|bone| corpse.trajectory.sample_bone(0.0, bone).unwrap().position);
        let mut min = launch.next().unwrap();
        let mut max = min;
        for point in launch {
            min = min.min(point);
            max = max.max(point);
        }
        let neck = rig.ragdoll_rig.as_ref().unwrap().nodes[node::NECK].bone;
        assert!(
            corpse.trajectory.sample_bone(0.0, neck).is_none(),
            "expected native body layout"
        );
        let bvh = &engine.map.as_ref().unwrap().collision_bvh;
        min.z = min.z.min(position[2]);
        let margin = Vec3::splat(96.0);
        let triangles = bvh.triangles_in_aabb((min - margin).to_array(), (max + margin).to_array());
        assert!(
            !triangles.is_empty(),
            "Inferno must supply local TriMesh geometry"
        );
        for step in 0..=120 {
            let age = step as f32 / 60.0;
            let skeleton = corpse.evaluate_skeleton(&rig.world_skeleton().parents, age);
            assert!(skeleton.iter().all(Mat4::is_finite));
            let pelvis_z = corpse.trajectory.sample_node(age, node::PELVIS)[2];
            assert!(
                pelvis_z > position[2] - 20.0,
                "corpse fell through Inferno at {age}s"
            );
        }
        let (model_path, local_triangles) = (&model.model_path, triangles.len());
        eprintln!(
            "[INFERNO VPHYS] {model_path} | 15 bodies, 14 joints, {local_triangles} local triangles | corpse bake and actor staging {bake_stage_ms:.2} ms"
        );
        assert_eq!(
            engine.render_frame_packet(320, 180, 0.016).len(),
            8 + 320 * 180 * 4
        );
    }
}
