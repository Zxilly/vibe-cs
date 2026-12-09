use std::{collections::BTreeMap, sync::Arc};

use glam::Mat4;
use vibe_cs_source_assets::{
    NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeKitSkeleton, NativeMotion,
    NativePoseClass,
};

use crate::{
    actor_cosmetics_gpu::GpuCosmeticModel,
    animation_rig::{AnimRig, SOURCE_TO_WORLD_MAT},
    camera::{CameraMode, source_to_world},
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
        engine.actor_prep.recycle(output);
        palette
    };

    assert!(submit(&mut engine, frame(DEATH - 1.0, Some(victim()))).is_none());
    let live_pose = engine
        .session(viewport)
        .unwrap()
        .anim_manager
        .last_live_pose("victim")
        .unwrap()
        .0
        .to_vec();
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
    assert_eq!(corpse.yaw_deg, 15.0);
    assert_eq!(
        corpse.launch_local[node::PELVIS].translation,
        live_pose[node::PELVIS].translation
    );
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
