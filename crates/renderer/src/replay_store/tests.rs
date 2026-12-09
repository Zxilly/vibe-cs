use serde_json::json;

use crate::{CameraMode, RenderCombatEvent, SceneFrameSnapshot};

use super::{
    NativeReplayStore, ReplayDecalCursor, ReplayRound, ReplaySupplements, ReplayViewControl,
    test_wire::{empty, envelope, payload},
};

fn replay(supplements: ReplaySupplements) -> NativeReplayStore {
    NativeReplayStore::from_arpl_bytes(&envelope(&payload()), supplements).unwrap()
}

fn rounds() -> Vec<ReplayRound> {
    vec![
        ReplayRound {
            start_tick: 100.0,
            end_tick: 139.0,
        },
        ReplayRound {
            start_tick: 140.0,
            end_tick: 148.0,
        },
    ]
}

fn snapshot(replay: &NativeReplayStore, tick: f64) -> SceneFrameSnapshot {
    replay.evaluate_snapshot(
        tick,
        &ReplayViewControl::default(),
        &mut ReplayDecalCursor::default(),
    )
}

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.0001,
        "got {actual}, expected {expected}"
    );
}

#[test]
fn decodes_appearance_motion_and_world_sections() {
    let replay = replay(ReplaySupplements::default());
    assert_eq!(replay.tick_bounds(), (100.0, 148.0));
    assert_eq!(replay.tick_rate(), 64.0);
    assert_eq!(replay.roster()[0].name, "Alice");
    assert_eq!(replay.roster()[0].team, "A");
    let hints: Vec<_> = replay.all_roster_cosmetic_hints().collect();
    assert_eq!(hints.len(), 2);
    assert_eq!(hints[0].1.character_def, Some(5036));
    assert_eq!(hints[0].1.weapon_item_def, Some(7));

    let initial = snapshot(&replay, 100.0);
    assert!(initial.players[0].has_c4);
    assert_eq!(initial.bomb.unwrap().holder_id.as_deref(), Some("alpha"));

    let frame = snapshot(&replay, 112.0);
    let player = &frame.players[0];
    assert!(player.has_defuser);
    assert_eq!(player.team, "CT");
    assert_eq!(player.inventory.len(), 1);
    assert_eq!(player.inventory[0].item_def, 7);
    assert_eq!(player.mesh_group_mask, Some(u64::MAX));
    assert_eq!(
        player.glove.as_ref().unwrap().paint.as_ref().unwrap().kit,
        10006
    );
    assert_eq!(player.weapon_paint.as_ref().unwrap().kit, 302);
    assert_eq!(player.weapon_stickers[0].sticker_id, 123);
    assert_eq!(player.weapon_stattrak, Some(3));
    assert_eq!(player.weapon_nametag.as_deref(), Some("Tagged"));
    assert_eq!(
        player.weapon_charm.as_ref().unwrap().anchor,
        Some([1.0, 2.0, 3.0])
    );
    assert!(player.left_handed && player.reloading && player.on_ladder && player.firing);
    assert!(player.needs_bolt_action && player.pin_pulled && player.secondary_fire);
    assert_eq!(player.viewmodel_fov, Some(68.0));
    assert_eq!(player.active_weapon_ammo, Some(27));
    assert_eq!(player.active_weapon_entity, Some(0x4107));
    assert_eq!(player.silencer_on, Some(true));
    assert_eq!(player.flash_capture_onset_tick, Some(114.0));
    near(player.throw_strength.unwrap(), 128.0 / 255.0);

    let smoke = &frame.utilities[0];
    assert_eq!(smoke.kind, "smoke");
    assert_eq!(smoke.position, [0.0, 10.0, 1.0]);
    assert_eq!(smoke.radius, 144.0);
    assert_eq!(smoke.smoke_field.as_deref(), Some(&[0, 128, 1, 0, 220][..]));
    assert_eq!(
        smoke.prev_smoke_field.as_deref(),
        Some(&[0, 128, 1, 0, 100][..])
    );
    near(smoke.smoke_field_mix, 0.3125);
    near(smoke.smoke_clock_sec.unwrap(), 712.0 / 64.0);
    near(smoke.smoke_color.unwrap()[1], (128.0_f32 / 255.0).powf(2.2));
    let inferno = &frame.utilities[1];
    assert_eq!(inferno.kind, "incendiary");
    assert_eq!(inferno.team.as_deref(), Some("T"));
    assert_eq!(inferno.fire_cells, [[21.0, -10.0, 3.0], [19.0, 6.0, 3.0]]);
    let grenade = &frame.utilities[2];
    assert!(grenade.flying);
    assert_eq!(grenade.position, [9.0, 3.0, 0.0]);
    assert_eq!(grenade.velocity, Some([32.0, 0.0, 0.0]));
    assert_eq!(frame.utilities[3].kind, "hegrenade");
    assert!(frame.dynamic_props[0].visible);
    near(frame.dynamic_props[1].angles[1], 180.0);

    assert_eq!(frame.tracers.len(), 2);
    for (shot, tracer) in (1..=2).zip(&frame.tracers) {
        assert_eq!(tracer.player_id.as_deref(), Some("alpha"));
        assert_eq!(tracer.weapon_item_def, Some(7));
        assert_eq!(tracer.shot_index, Some(shot));
        assert!(tracer.silenced);
    }
    assert!(frame.events.iter().any(|event| matches!(event,
        RenderCombatEvent::Fire { tick: 112.0, player_id, weapon_item_def: Some(7), silenced: true, .. }
        if player_id == "alpha")));
    assert!(
        !frame
            .events
            .iter()
            .any(|event| matches!(event, RenderCombatEvent::Kill { .. }))
    );
    assert!(frame.round_decal_events.iter().any(|event| matches!(event,
        RenderCombatEvent::GrenadeDetonate { extinguished_tick: Some(125.0), grenade, .. }
        if grenade == "incendiary")));

    let later = snapshot(&replay, 116.0);
    assert!(!later.dynamic_props[0].visible);
    assert_eq!(later.bomb.unwrap().explode_at_tick, Some(2676.0));
    assert!(later.events.iter().any(|event| matches!(
        event,
        RenderCombatEvent::Breakable {
            tick: 116.0,
            entity_index: 44,
            ..
        }
    )));
    assert!(later.events.iter().any(|event| matches!(
        event,
        RenderCombatEvent::Hurt {
            tick: 113.0,
            damage: 75.0,
            armor_damage: 10.0,
            ..
        }
    )));
    let expired_field = snapshot(&replay, 140.0);
    assert_eq!(
        expired_field.utilities[0].smoke_field.as_deref(),
        Some(&[][..])
    );
    assert!(expired_field.utilities[0].prev_smoke_field.is_none());
}

#[test]
fn interpolates_motion_inside_brackets_and_stops_at_boundaries() {
    let replay = replay(ReplaySupplements {
        rounds: Some(rounds()),
        ..Default::default()
    });
    for (alpha, velocity) in [(0.25, 112.0), (0.5, 128.0), (0.75, 144.0)] {
        let frame = snapshot(&replay, 108.0 + f64::from(alpha) * 8.0);
        let player = &frame.players[0];
        near(player.position[0], 8.0 + 16.0 * alpha);
        near(player.position[1], -4.0);
        near(player.yaw, 170.0 + 20.0 * alpha);
        near(player.pitch, 16.0 * alpha);
        near(player.velocity[0], velocity);
        near(player.duck, alpha);
        near(player.eye_offset_z.unwrap(), 64.0 - 16.0 * alpha);
        assert_eq!(player.aim_punch, [8.0 * alpha, 16.0 * alpha]);
        assert_eq!(player.view_punch, [4.0 * alpha, -8.0 * alpha, 12.0 * alpha]);
        assert_eq!(player.on_ground, alpha < 0.5);
        assert_eq!(frame.players[1].position, [2.0, 0.0, 0.0]);
    }
    near(snapshot(&replay, 116.0).players[0].velocity[0], 160.0);
    assert_eq!(snapshot(&replay, 136.0).players[0].position[0], 80.0);
    assert_eq!(snapshot(&replay, 1_000.0).players[0].position[0], 128.0);
    assert_eq!(snapshot(&replay, -1_000.0).players[0].position[0], 0.0);
    assert_eq!(snapshot(&replay, f64::NAN).tick, 100.0);
}

#[test]
fn suppresses_interpolation_on_teleport_pawn_change_and_weapon_swap() {
    let mut replay = replay(ReplaySupplements::default());
    replay.replay.frames[2].players[0].position[0] = 600.0;
    let teleported = snapshot(&replay, 112.0);
    near(teleported.players[0].position[0], 8.0);
    near(teleported.players[0].velocity[0], 64.0);
    near(teleported.players[0].yaw, 170.0);

    let next = &mut replay.replay.frames[2].players[0];
    next.position[0] = 24.0;
    next.motion.pawn_entity = Some(0x810a);
    let replaced = snapshot(&replay, 112.0);
    near(replaced.players[0].position[0], 8.0);

    let next = &mut replay.replay.frames[2].players[0];
    next.motion.pawn_entity = Some(0x8109);
    next.motion.weapon_entity = Some(0x4108);
    let swapped = snapshot(&replay, 112.0);
    near(swapped.players[0].position[0], 16.0);
    assert_eq!(swapped.players[0].aim_punch, [0.0; 2]);
    assert_eq!(swapped.players[0].view_punch, [2.0, -4.0, 6.0]);
}

#[test]
fn preserves_round_kills_and_tracks_decal_deltas() {
    let replay = replay(ReplaySupplements {
        rounds: Some(rounds()),
        ..Default::default()
    });
    let mut cursor = ReplayDecalCursor::default();
    let mut sample =
        |tick| replay.evaluate_snapshot(tick, &ReplayViewControl::default(), &mut cursor);
    let before = sample(111.0);
    assert_eq!(before.round_number, Some(1));
    assert_eq!(before.round_decal_events.len(), 4);
    assert_eq!(before.round_decal_revision, Some(1));
    let forward = sample(113.0);
    assert!(forward.round_decal_events.is_empty());
    assert_eq!(forward.round_decal_base_count, Some(4));
    assert_eq!(forward.round_decal_append.unwrap().len(), 3);
    assert_eq!(forward.round_decal_revision, Some(2));
    let unchanged = sample(113.5);
    assert_eq!(unchanged.round_decal_revision, Some(2));
    assert_eq!(unchanged.round_decal_base_count, Some(7));
    assert!(unchanged.round_decal_append.is_none());

    let late = sample(138.0);
    assert_eq!(late.events.len(), 2); // Full-round kill and recent C4 explosion.
    assert!(
        late.events
            .iter()
            .any(|event| matches!(event, RenderCombatEvent::Kill {
        tick: 113.0, victim_id, headshot: true, weapon: Some(weapon), force_bone: Some(7),
        death_yaw: Some(91.0), ragdoll_origin: Some([12.0, 13.0, 14.0]),
        impact_position: Some([10.0, 11.0, 56.0]), ragdoll_velocity: Some([40.0, 5.0, -1.0]),
        ragdoll_force: Some([1.0, 0.0, 0.0]), force_is_direction: true, ..
    } if victim_id == "bravo" && weapon == "ak47"))
    );
    assert_eq!(late.round_decal_revision, Some(3));
    assert_eq!(late.round_decal_append.unwrap().len(), 2);

    let back = sample(110.0);
    assert_eq!(back.round_decal_events.len(), 4);
    assert!(back.round_decal_append.is_none());
    assert_eq!(back.round_decal_base_count, None);
    assert_eq!(back.round_decal_revision, Some(4));
    let next_round = sample(140.0);
    assert_eq!(next_round.round_number, Some(2));
    assert_eq!(next_round.round_decal_revision, Some(5));
    assert!(next_round.round_decal_events.is_empty());
    assert!(next_round.round_decal_base_count.is_none());
    assert!(
        !next_round
            .events
            .iter()
            .any(|event| matches!(event, RenderCombatEvent::Kill { .. }))
    );

    cursor.reset();
    let reset = replay.evaluate_snapshot(146.0, &ReplayViewControl::default(), &mut cursor);
    assert_eq!(reset.round_decal_revision, Some(6));
    assert!(reset.round_decal_base_count.is_none());
}

#[test]
fn samples_supplementary_drops_and_camera_path() {
    let supplements = serde_json::from_value(json!({
        "rounds": [{"startTick": 100, "endTick": 139}, {"startTick": 140, "endTick": 148}],
        "cameraSamples": [
            {"tick": 108, "position": {"x": 0, "y": 0, "z": 64}, "quaternion": [0, 0, 0, 1], "fov": 80},
            {"tick": 116, "position": {"x": 8, "y": 16, "z": 72}, "quaternion": [0, 0, 1, 0], "fov": 100}
        ],
        "cameraDiagnostics": [{}, {"targetInView": false}],
        "cameraAspectRatio": 1.5,
        "droppedWeaponSchedules": [{
            "startTick": 100, "endTick": 139, "changes": [
                {"tick": 112, "weapons": [{"itemDef": 7, "position": [10, 20, 30]}]},
                {"tick": 124, "weapons": []}
            ]
        }]
    })).unwrap();
    let replay = replay(supplements);
    let mut cursor = ReplayDecalCursor::default();
    let control = ReplayViewControl {
        mode: Some(CameraMode::Camera),
        cutaway: true,
        show_players: true,
        show_utilities: true,
        show_bomb: true,
        selected_player_id: Some("alpha".into()),
        ..Default::default()
    };
    let frame = replay.evaluate_snapshot(112.0, &control, &mut cursor);
    assert!(frame.show_players && frame.show_utilities && frame.show_bomb);
    assert_eq!(frame.selected_player_id.as_deref(), Some("alpha"));
    assert_eq!(frame.dropped_weapons[0].item_def, Some(7));
    assert_eq!(frame.camera_aspect_ratio, Some(1.5));
    assert!(!frame.cutaway);
    assert!(frame.camera_path.is_empty());
    let camera = frame.camera_pose.unwrap();
    assert_eq!(camera.position, [4.0, 8.0, 68.0]);
    near(camera.yaw, 90.0);
    near(camera.fov, 90.0);
    assert!(camera.has_issue);
    assert_eq!(snapshot(&replay, 120.0).camera_path.len(), 2);
    assert_eq!(snapshot(&replay, 120.0).camera_pose.unwrap().tick, 116.0);
    assert!(snapshot(&replay, 125.0).dropped_weapons.is_empty());
}

#[test]
fn rejects_malformed_envelopes_and_wire_sections() {
    let payload = payload();
    let good = envelope(&payload);
    for length in [0, 7, 15, 16, good.len() / 2, good.len() - 4, good.len() - 1] {
        assert!(
            NativeReplayStore::from_arpl_bytes(&good[..length], ReplaySupplements::default())
                .is_err(),
            "truncated envelope length {length}"
        );
    }
    for index in [0, 4, 6, 8, 11, 12] {
        let mut invalid = good.clone();
        invalid[index] ^= 0x80;
        assert!(
            NativeReplayStore::from_arpl_bytes(&invalid, ReplaySupplements::default()).is_err()
        );
    }
    let mut trailing = good.clone();
    trailing.extend_from_slice(&[0; 4]);
    assert!(NativeReplayStore::from_arpl_bytes(&trailing, ReplaySupplements::default()).is_err());
    for length in [1, 50, payload.len() / 2, payload.len() - 1] {
        assert!(
            NativeReplayStore::from_arpl_bytes(
                &envelope(&payload[..length]),
                ReplaySupplements::default()
            )
            .is_err()
        );
    }
    let mut malformed = payload.clone();
    let smoke_span = malformed
        .windows(5)
        .position(|bytes| bytes == [0, 128, 1, 0, 220])
        .unwrap();
    malformed[smoke_span + 4] = 0;
    assert!(
        NativeReplayStore::from_arpl_bytes(&envelope(&malformed), ReplaySupplements::default())
            .is_err()
    );
    let mut trailing = payload;
    trailing.push(0);
    assert!(
        NativeReplayStore::from_arpl_bytes(&envelope(&trailing), ReplaySupplements::default())
            .is_err()
    );
}

#[test]
fn accepts_an_empty_match() {
    let replay =
        NativeReplayStore::from_arpl_bytes(&empty(), ReplaySupplements::default()).unwrap();
    assert_eq!(replay.tick_bounds(), (0.0, 0.0));
    let snapshot = snapshot(&replay, 17.5);
    assert_eq!(snapshot.tick, 17.5);
    assert!(
        snapshot.players.is_empty() && snapshot.utilities.is_empty() && snapshot.events.is_empty()
    );
}
