use serde_json::json;

use crate::{
    CameraMode, RenderAim, RenderCombatEvent, RenderPoseFrame, RenderPoseSample, SceneFrameSnapshot,
};

use super::{
    NativeReplayStore, ReplayDecalCursor, ReplayRound, ReplaySupplements, ReplayViewControl,
    test_wire::{POSE_CLIP, empty, envelope, payload},
};

fn decode(bytes: &[u8], supplements: ReplaySupplements) -> super::Result<NativeReplayStore> {
    let data = super::NativeReplayData::decode(bytes)?;
    NativeReplayStore::new(std::sync::Arc::new(data), supplements)
}

fn edit_frames(store: &mut NativeReplayStore) -> &mut [super::frames::Frame] {
    &mut std::sync::Arc::get_mut(&mut store.data)
        .unwrap()
        .replay
        .frames
}

fn replay(supplements: ReplaySupplements) -> NativeReplayStore {
    decode(&envelope(&payload()), supplements).unwrap()
}

#[test]
#[ignore = "requires VIBE_REPLAY_V18_BIN from the Cologne Mirage replay"]
fn real_mirage_smoke_matches_source_keyframes() {
    let data = std::fs::read(std::env::var_os("VIBE_REPLAY_V18_BIN").unwrap()).unwrap();
    let store = decode(&data, ReplaySupplements::default()).unwrap();
    assert_eq!(store.data.replay.frames.len(), 56_461);
    for tick in [8897, 8898] {
        assert!(
            store
                .data
                .replay
                .frames
                .binary_search_by_key(&tick, |f| f.tick)
                .is_ok()
        );
    }
    let flight = snapshot(&store, 8903.0);
    near(flight.server_time_sec.unwrap(), 166_450.0 / 64.0);
    let grenade = flight
        .utilities
        .iter()
        .find(|entity| entity.id.as_deref() == Some("projectile:311:772"))
        .unwrap();
    assert!(grenade.flying);
    assert_eq!(grenade.angles, Some([-24.984_375, 132.453_13, 93.921_875]));
    let mut seen = std::collections::HashSet::new();
    let mut hash = flate2::Crc::new();
    let mut count = 0;
    for frame in &store.data.replay.frames {
        for field in frame.projectiles.iter().filter_map(|p| p.smoke.as_deref()) {
            if !seen.insert(field.as_ptr()) {
                continue;
            }
            for step in field {
                hash.update(&step.tick.to_le_bytes());
                hash.update(&step.server_tick.to_le_bytes());
                hash.update(&u32::try_from(step.cells.len()).unwrap().to_le_bytes());
                hash.update(&step.cells);
                count += 1;
            }
        }
    }
    // Computed over the original replay_probe JSON before compression.
    assert_eq!(seen.len(), 135);
    assert_eq!(count, 26_584);
    assert_eq!(hash.sum(), 0x47ff_36e9);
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
    assert_eq!(initial.utilities[2].angles, Some([-75.5, -148.25, 167.875]));
    assert!(snapshot(&replay, 124.0).utilities[2].angles.is_none());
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
    assert_eq!(player.weapon_switch_tick, Some(95.0));
    assert_eq!(player.viewmodel_offset, Some([1.25, -0.5, -1.75]));
    assert_eq!(player.active_weapon_ammo, Some(27));
    assert_eq!(player.active_weapon_entity, Some(0x4107));
    assert_eq!(player.silencer_on, Some(true));
    assert_eq!(player.flash_onset_tick, None);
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
    near(smoke.smoke_color.unwrap()[1], 128.0_f32 / 255.0);
    let inferno = &frame.utilities[1];
    assert_eq!(inferno.kind, "incendiary");
    assert_eq!(inferno.team.as_deref(), Some("T"));
    assert_eq!(
        inferno.fire_cells,
        [
            crate::RenderFireCell {
                position: [21.0, -10.0, 3.0],
                birth_sec: 0.0
            },
            crate::RenderFireCell {
                position: [19.0, 6.0, 3.0],
                birth_sec: 0.125
            },
        ]
    );
    let grenade = &frame.utilities[2];
    assert!(grenade.flying);
    assert_eq!(grenade.position, [9.0, 3.0, 0.0]);
    assert_eq!(grenade.velocity, Some([32.0, 0.0, 0.0]));
    near(grenade.angles.unwrap()[1].abs(), 180.0);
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
        RenderCombatEvent::Fire { tick: 112.0, player_id, weapon_item_def: Some(7), silenced: true,
            ray: Some(crate::RenderFireRay { origin: [24.0, -4.0, 48.0], pitch: -12.5, yaw: 135.0, shot_index: 2 }), .. }
        if player_id == "alpha")));
    assert!(!frame.events.iter().any(|event| matches!(
        event,
        RenderCombatEvent::Kill { .. } | RenderCombatEvent::Hurt { .. }
    )));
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
fn stride_interpolates_forward_through_the_phase_wrap() {
    let replay = replay(ReplaySupplements::default());
    assert_eq!(snapshot(&replay, 104.0).players[0].stride_phase, Some(0.0));
    assert_eq!(
        snapshot(&replay, 106.0).players[0].stride_phase,
        Some(0.03125)
    );
}

#[test]
fn weapon_inspection_wire_requires_a_valid_start_and_sync_step() {
    use super::{motion::Motion, wire::Reader};

    // Inspect, weapon handle, settings, switch age, inspect age, intro step.
    let bytes = [0x90, 0, 0x88, 7, 65, 0, 64, 5, 1, 3, 0, 0xdf, 3];
    let motion = Motion::read(&mut Reader(&bytes), 100).unwrap();
    assert_eq!(motion.weapon_switch_tick, Some(95));
    assert!(motion.weapon_draw_alt);
    assert_eq!(motion.weapon_inspect, Some((97, 991)));
    let mut invalid = bytes;
    invalid[8] = 2;
    assert!(Motion::read(&mut Reader(&invalid), 100).is_err());
    invalid = bytes;
    invalid[9] = 6;
    assert!(Motion::read(&mut Reader(&invalid), 100).is_err());
    invalid = bytes;
    invalid[11..].fill(0);
    assert!(Motion::read(&mut Reader(&invalid), 100).is_err());
    assert!(Motion::read(&mut Reader(&[0x90, 0, 0, 3, 0, 0xdf, 3]), 100).is_err());
}

#[test]
fn inspection_starts_at_the_packet_tick_on_the_same_pawn_and_weapon() {
    let mut replay = replay(ReplaySupplements::default());
    edit_frames(&mut replay)[2].players[0].motion.weapon_inspect = Some((113, 991));
    let at = |replay: &NativeReplayStore, tick| snapshot(replay, tick).players[0].weapon_inspect;
    assert_eq!(at(&replay, 112.99), None);
    assert_eq!(at(&replay, 113.0), Some((113.0, 991)));
    edit_frames(&mut replay)[2].players[0].motion.pawn_entity = Some(0x4123);
    assert_eq!(at(&replay, 113.0), None);
    let next = &mut edit_frames(&mut replay)[2].players[0];
    next.motion.pawn_entity = Some(0x8109);
    next.motion.weapon_entity = Some(0x4108);
    assert_eq!(at(&replay, 113.0), None);
    edit_frames(&mut replay)[2].players[0]
        .motion
        .weapon_switch_tick = Some(111);
    assert_eq!(at(&replay, 112.99), None);
    assert_eq!(at(&replay, 113.0), Some((113.0, 991)));
}

#[test]
fn deploy_uses_packet_tick_without_leaking_next_health_or_flash() {
    let mut replay = replay(ReplaySupplements::default());
    let next = &mut edit_frames(&mut replay)[2].players[0];
    next.motion.weapon_entity = Some(0x4108);
    next.motion.weapon_switch_tick = Some(111);
    next.motion.weapon_draw_alt = true;
    next.health = 7;
    let before = &snapshot(&replay, 110.99).players[0];
    let draw = &snapshot(&replay, 111.0).players[0];
    assert_eq!(before.active_weapon_entity, Some(0x4107));
    assert_eq!(draw.active_weapon_entity, Some(0x4108));
    assert_eq!(draw.weapon_switch_tick, Some(111.0));
    assert!(!before.weapon_draw_alt && draw.weapon_draw_alt);
    assert_eq!(draw.health, before.health);
    assert_eq!(draw.flash_remaining, 0.0);
    assert_eq!(snapshot(&replay, 116.0).players[0].health, 7);
}

#[test]
fn flash_begins_on_its_packet_between_world_samples_and_stays_with_the_pawn() {
    let mut replay = replay(ReplaySupplements::default());
    edit_frames(&mut replay)[2].players[0].health = 17;
    let at = |replay: &NativeReplayStore, tick| snapshot(replay, tick).players.remove(0);
    assert_eq!(at(&replay, 113.999).flash_onset_tick, None);
    let onset = at(&replay, 114.0);
    assert_eq!(onset.health, 100);
    assert_eq!(onset.flash_onset_tick, Some(114.0));
    assert_eq!(onset.flash_max_alpha, 210.0);
    near(onset.flash_remaining, 2.0 + 2.0 / 64.0);
    for tick in [115.7, 116.0] {
        let p = at(&replay, tick);
        near(p.flash_duration, onset.flash_remaining);
        near(
            p.flash_remaining,
            2.0 + (116.0 - tick.floor()) as f32 / 64.0,
        );
    }
    edit_frames(&mut replay)[2].players[0].motion.pawn_entity = Some(0x4123);
    assert_eq!(at(&replay, 115.7).flash_onset_tick, None);
}

#[test]
fn spectator_eye_and_remote_pawn_use_render_time_without_moving_events() {
    let mut replay = replay(ReplaySupplements::default());
    let pose = edit_frames(&mut replay)[1].players[0]
        .pose
        .as_mut()
        .unwrap();
    pose.velocity = Some([128.0, 0.0, 0.0]);
    let pose = *pose;
    let next = &mut edit_frames(&mut replay)[2].players[0];
    next.pose = Some(pose);
    next.health = 7;
    next.motion.weapon_entity = Some(0x4108);

    let frame = snapshot(&replay, 112.0);
    let player = &frame.players[0];
    assert!(player.firing);
    assert_eq!(player.flash_onset_tick, None);
    near(player.position[0], 12.0);
    near(player.pose.as_ref().unwrap().alpha, 0.25);
    near(player.yaw, 175.0);
    let boundary = snapshot(&replay, 116.0);
    near(boundary.players[0].position[0], 20.0);
    assert_eq!(boundary.players[0].health, 7);
    assert_eq!(boundary.players[0].active_weapon_entity, Some(0x4108));

    for mode in [CameraMode::Pov, CameraMode::Camera] {
        let view = ReplayViewControl {
            mode: Some(mode),
            ..Default::default()
        };
        let pov = replay.evaluate_snapshot(112.0, &view, &mut ReplayDecalCursor::default());
        near(pov.players[0].position[0], 12.0);
    }
    edit_frames(&mut replay)[2].players[0].motion.pawn_entity = Some(0x810a);
    near(snapshot(&replay, 116.0).players[0].position[0], 24.0);
}

#[test]
fn terminal_airborne_packet_moves_only_the_hull_on_the_observer_clock() {
    let mut replay = replay(ReplaySupplements::default());
    let frames = edit_frames(&mut replay);
    frames[1].players[0].motion = frames[2].players[0].motion;
    frames[1].players[0].pose.as_mut().unwrap().velocity = Some([128.0, 0.0, -320.0]);
    let next = &mut frames[2].players[0];
    next.alive = false;
    next.health = 0;
    next.position[2] = -40.0;

    let frame = snapshot(&replay, 112.0);
    let pawn = &frame.players[0];
    assert!(pawn.alive && !pawn.on_ground);
    assert_eq!(pawn.health, 100);
    near(pawn.position[0], 12.0);
    near(pawn.position[2], -10.0);
    near(pawn.yaw, 170.0);
    assert_eq!(pawn.velocity, [128.0, 0.0, -320.0]);
    assert!(pawn.pose.as_ref().unwrap().to.is_none());
    edit_frames(&mut replay)[2].players[0].motion.pawn_entity = Some(0x810a);
    near(snapshot(&replay, 112.0).players[0].position[0], 8.0);
}

#[test]
fn interpolates_motion_inside_brackets_and_stops_at_boundaries() {
    let mut replay = replay(ReplaySupplements {
        rounds: Some(rounds()),
        ..Default::default()
    });
    edit_frames(&mut replay)[1].players[0].pose = None;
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
        assert_eq!(player.aim_punch, [0.0; 2]);
        assert_eq!(player.view_punch, [0.0; 3]);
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
    edit_frames(&mut replay)[1].players[0].pose = None;
    edit_frames(&mut replay)[2].players[0].position[0] = 600.0;
    let teleported = snapshot(&replay, 112.0);
    near(teleported.players[0].position[0], 8.0);
    near(teleported.players[0].velocity[0], 64.0);
    near(teleported.players[0].yaw, 170.0);

    let next = &mut edit_frames(&mut replay)[2].players[0];
    next.position[0] = 24.0;
    next.motion.pawn_entity = Some(0x810a);
    let replaced = snapshot(&replay, 112.0);
    near(replaced.players[0].position[0], 8.0);

    let next = &mut edit_frames(&mut replay)[2].players[0];
    next.motion.pawn_entity = Some(0x8109);
    next.motion.weapon_entity = Some(0x4108);
    let swapped = snapshot(&replay, 112.0);
    near(swapped.players[0].position[0], 16.0);
    assert_eq!(swapped.players[0].aim_punch, [0.0; 2]);
    assert_eq!(swapped.players[0].view_punch, [0.0; 3]);
}

#[test]
fn manual_cycle_keeps_the_shot_after_firing_ends_until_the_round_changes() {
    let mut replay = replay(ReplaySupplements {
        rounds: Some(rounds()),
        ..Default::default()
    });
    for item in [9, 40, 27, 29, 35] {
        std::sync::Arc::get_mut(&mut replay.data)
            .unwrap()
            .combat
            .fires[0]
            .weapon = item;
        let retained = |tick| {
            let snap = snapshot(&replay, tick);
            assert!(snap.players.iter().all(|p| !p.firing));
            snap.events.iter().any(|event| {
                matches!(event,
                RenderCombatEvent::Fire { weapon_item_def: Some(id), .. } if *id == u32::from(item))
            })
        };
        assert!(retained(138.));
        assert!(!retained(140.));
    }
}

#[test]
fn decal_history_includes_only_untraced_fire_rays_across_appends_and_seeks() {
    let mut data = super::NativeReplayData::decode(&envelope(&payload())).unwrap();
    let ray = data.combat.fires[2].ray.unwrap();
    data.combat.fires[0].tick = 105;
    data.combat.fires[0].ray = Some(ray);
    // Deliver the trace for the third fire a tick later. It must not leave
    // both a predicted mark on tick 112 and the recorded one on tick 113.
    assert_eq!(data.combat.traces[1].fire, Some(2));
    data.combat.traces[1].tick = 113;
    let replay = NativeReplayStore::new(data.into(), ReplaySupplements::default()).unwrap();
    let mut cursor = ReplayDecalCursor::default();
    let mut sample =
        |tick| replay.evaluate_snapshot(tick, &ReplayViewControl::default(), &mut cursor);
    let fires = |events: &[RenderCombatEvent]| {
        events
            .iter()
            .filter_map(|event| match event {
                RenderCombatEvent::Fire {
                    tick, ray: Some(_), ..
                } => Some(*tick),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(fires(&sample(104.).round_decal_events).len(), 0);
    assert_eq!(fires(&sample(105.).round_decal_append.unwrap()), [105.]);
    assert!(sample(105.).round_decal_append.is_none());
    assert_eq!(fires(&sample(112.).round_decal_append.unwrap()).len(), 0);
    let trace = sample(113.).round_decal_append.unwrap();
    assert!(
        trace
            .iter()
            .any(|ev| matches!(ev, RenderCombatEvent::Impact { tick: 113., .. }))
    );
    assert_eq!(fires(&trace).len(), 0);
    assert_eq!(fires(&sample(109.).round_decal_events), [105.]);
    assert_eq!(fires(&snapshot(&replay, 138.).round_decal_events), [105.]);
}

#[test]
fn death_lookahead_is_open_at_the_current_tick_and_stops_at_round_boundaries() {
    let store = replay(ReplaySupplements::default());
    assert!(store.next_death(112.25, 112.99).is_none());
    let kill = store.next_death(112.5, 113.0).unwrap();
    assert!(matches!(kill, RenderCombatEvent::Kill { victim_id, .. } if victim_id == "bravo"));
    assert!(store.next_death(113.0, 114.0).is_none());
    // Another viewport or a backward seek can query the same event again.
    assert!(std::ptr::eq(kill, store.next_death(112.0, 114.0).unwrap()));

    let split = replay(ReplaySupplements {
        rounds: Some(vec![
            ReplayRound {
                start_tick: 100.0,
                end_tick: 112.0,
            },
            ReplayRound {
                start_tick: 113.0,
                end_tick: 148.0,
            },
        ]),
        ..Default::default()
    });
    assert!(split.next_death(112.0, 113.0).is_none());
    assert!(split.next_death(112.5, 113.0).is_none());
}

#[test]
fn simultaneous_death_lookahead_matches_the_bake_order() {
    let mut store = replay(ReplaySupplements::default());
    let deaths = &mut std::sync::Arc::get_mut(&mut store.data)
        .unwrap()
        .combat
        .deaths;
    let mut second = deaths[0].clone();
    let RenderCombatEvent::Kill { victim_id, .. } = &mut second else {
        panic!("fixture must contain a kill")
    };
    *victim_id = "alpha".into();
    deaths.insert(1, second);
    assert!(
        matches!(store.next_death(112.5, 113.0), Some(RenderCombatEvent::Kill { victim_id, .. }) if victim_id == "alpha")
    );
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
    assert_eq!(late.events.len(), 3); // Kill, C4 explosion and the fading damage overlay.
    assert!(
        late.events
            .iter()
            .any(|e| matches!(e, RenderCombatEvent::Hurt { .. }))
    );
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
    assert!(!next_round.events.iter().any(|event| matches!(
        event,
        RenderCombatEvent::Kill { .. } | RenderCombatEvent::Hurt { .. }
    )));

    cursor.reset();
    let reset = replay.evaluate_snapshot(146.0, &ReplayViewControl::default(), &mut cursor);
    assert_eq!(reset.round_decal_revision, Some(6));
    assert!(reset.round_decal_base_count.is_none());
}

#[test]
fn samples_drops_from_packets_and_supplementary_camera_path() {
    let supplements = serde_json::from_value(json!({
        "rounds": [{"startTick": 100, "endTick": 139}, {"startTick": 140, "endTick": 148}],
        "cameraSamples": [
            {"tick": 108, "position": {"x": 0, "y": 0, "z": 64}, "quaternion": [0, 0, 0, 1], "fov": 80},
            {"tick": 116, "position": {"x": 8, "y": 16, "z": 72}, "quaternion": [0, 0, 1, 0], "fov": 100}
        ],
        "cameraDiagnostics": [{}, {"targetInView": false}],
        "cameraAspectRatio": 1.5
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
    assert!(frame.dropped_weapons.is_empty());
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
    assert!(snapshot(&replay, 113.999).dropped_weapons.is_empty());
    assert_eq!(
        snapshot(&replay, 114.0).dropped_weapons[0].position[2],
        54.0
    );
    let airborne = snapshot(&replay, 117.0).dropped_weapons;
    assert_eq!(airborne.len(), 2);
    assert_eq!(airborne[0].item_def, Some(4));
    assert_eq!(airborne[1].weapon.as_deref(), Some("weapon_taser"));
    assert_eq!(airborne[0].position, [10.0, 12.0, 52.0]);
    near(airborne[0].angles[1].abs(), 180.0);
    assert_eq!(snapshot(&replay, 125.99).dropped_weapons.len(), 2);
    let after_pickup = snapshot(&replay, 126.0).dropped_weapons;
    assert_eq!(after_pickup.len(), 1);
    assert_eq!(after_pickup[0].id, airborne[1].id);
    assert_eq!(after_pickup[0].position[2], 50.0);
    assert_eq!(
        snapshot(&replay, 116.0).dropped_weapons[0].position[2],
        53.0
    );
    assert!(snapshot(&replay, 141.0).dropped_weapons.is_empty());
}

#[test]
fn detached_weapons_appear_with_the_first_received_packet_at_each_capture_rate() {
    let replay = replay(ReplaySupplements::default());
    let at = |fps, age| {
        let control = ReplayViewControl {
            shot: Some(super::ReplayShot {
                start_tick: 96,
                fps,
                pov: None,
            }),
            ..Default::default()
        };
        replay
            .evaluate_snapshot(113.0 + age, &control, &mut ReplayDecalCursor::default())
            .dropped_weapons
    };
    for (fps, delay) in [(30, 64.0 / 30.0), (60, 64.0 / 60.0), (120, 1.0)] {
        assert!(at(fps, delay - 0.01).is_empty());
        let drops = at(fps, delay + 0.01);
        assert_eq!(drops.len(), 2);
        let interpolated = (delay as f32 + 0.01 - 2.0).max(0.0);
        near(drops[0].position[2], 54.0 - interpolated);
        assert_eq!(at(fps, 4.0)[0].position[2], 52.0);
        assert_eq!(at(fps, 13.0).len(), 1);
    }
}

#[test]
fn rejects_invalid_dropped_weapon_trajectories() {
    let bytes = payload();
    let offset = bytes
        .windows(4)
        .position(|w| w == 6_635_896_u32.to_le_bytes())
        .unwrap();
    for (delta, value) in [
        (0, 0),
        (0, 0x00ff_ffff),
        (4, 117),
        (4, 149),
        (10, 112),
        (38, 113),
        (14, f32::NAN.to_bits()),
        (26, 181f32.to_bits()),
        (68, 6_635_896),
    ] {
        let mut bad = bytes.clone();
        let begin = offset + delta;
        bad[begin..begin + 4].copy_from_slice(&value.to_le_bytes());
        assert!(
            decode(&envelope(&bad), ReplaySupplements::default()).is_err(),
            "offset {delta}, value {value}"
        );
    }
}

#[test]
fn server_time_tracks_fractional_seeks_even_outside_the_smoke_journal() {
    let store = replay(ReplaySupplements::default());
    for tick in [144.25, 100.0, 111.75, 144.25] {
        let frame = snapshot(&store, tick);
        let time = frame.server_time_sec.unwrap();
        near(time, ((tick + 600.0) / 64.0) as f32);
        if let Some(smoke_time) = frame.utilities.iter().find_map(|u| u.smoke_clock_sec) {
            near(time, smoke_time);
        }
    }
}

#[test]
fn pov_flight_uses_observer_time_without_delaying_world_effects() {
    let mut store = replay(ReplaySupplements::default());
    // Flight enters at tick 108 and leaves at tick 132 in the live data.
    edit_frames(&mut store)[0].projectiles.retain(|p| !p.flying);
    let sample = |tick| {
        store.evaluate_snapshot(
            tick,
            &ReplayViewControl {
                mode: Some(CameraMode::Pov),
                ..Default::default()
            },
            &mut ReplayDecalCursor::default(),
        )
    };
    let frame = sample(112.0);
    let grenade = frame.utilities.iter().find(|p| p.flying).unwrap();
    assert_eq!(grenade.position, [8.0, 3.0, 0.0]);
    near(grenade.angles.unwrap()[1], 179.5);
    near(grenade.age_sec, 10.0 / 64.0);
    near(frame.utilities[0].smoke_clock_sec.unwrap(), 712.0 / 64.0);
    assert!(
        frame
            .utilities
            .iter()
            .any(|p| p.kind == "hegrenade" && !p.flying)
    );
    assert!(!sample(109.99).utilities.iter().any(|p| p.flying));
    assert!(sample(110.0).utilities.iter().any(|p| p.flying));
    assert!(!sample(132.0).utilities.iter().any(|p| p.flying));
    assert_eq!(sample(112.0).utilities[2].angles, grenade.angles);
}

#[test]
fn pov_flight_blends_from_spawn_when_capture_skips_the_first_packet() {
    let mut store = replay(ReplaySupplements::default());
    let frames = edit_frames(&mut store);
    frames[0].projectiles.retain(|p| !p.flying);
    for frame in &mut frames[1..] {
        for grenade in frame.projectiles.iter_mut().filter(|p| p.flying) {
            grenade.start = 108;
        }
    }
    let sample = |tick, fps, mode| {
        store
            .evaluate_snapshot(
                tick,
                &ReplayViewControl {
                    mode: Some(mode),
                    shot: Some(super::ReplayShot {
                        start_tick: 100,
                        fps,
                        pov: None,
                    }),
                    ..Default::default()
                },
                &mut ReplayDecalCursor::default(),
            )
            .utilities
            .into_iter()
            .find(|p| p.flying)
    };
    // Frame 5 interpolates between packets 107 and 109. The canister
    // appears at tick 108 so the left transform is its initial pose.
    let tick = 100.0 + 5.0 * 64.0 / 30.0;
    let grenade = sample(tick, 30, CameraMode::Pov).unwrap();
    near(grenade.position[0], 7.0 + 0.5 * 5.0 / 6.0);
    near(grenade.age_sec, 5.0 / 6.0 / 64.0);
    assert!(sample(109.99, 30, CameraMode::Pov).is_none());
    for fps in [60, 120] {
        // At 120 fps the previous frame can see packet 108 before it is
        // available on the server clock. Both clocks have to reach it.
        assert!(sample(108.99, fps, CameraMode::Pov).is_none());
        let initial = sample(109.15, fps, CameraMode::Pov).unwrap();
        assert_eq!(initial.position, [7., 3., 0.]);
        assert_eq!(initial.age_sec, 0.);
        let held = sample(109.95, fps, CameraMode::Pov).unwrap();
        assert_eq!(held.position, initial.position);
        assert_eq!(held.angles, initial.angles);
        let flight = sample(tick, fps, CameraMode::Pov).unwrap();
        near(flight.position[0], 7.0 + 0.5 * 2.0 / 3.0);
    }
    let follow = sample(tick, 30, CameraMode::Follow).unwrap();
    near(follow.position[0], 7.0 + 0.5 * 8.0 / 3.0);
    let later = sample(112.0, 30, CameraMode::Pov).unwrap();
    near(later.position[0], 8.0);
    let seek = sample(tick, 30, CameraMode::Pov).unwrap();
    assert_eq!(seek.position, grenade.position);
    assert_eq!(seek.angles, grenade.angles);
}

#[test]
fn pov_flight_blends_processed_packets_across_a_bounce_without_blending_velocity() {
    let mut store = replay(ReplaySupplements::default());
    let frames = edit_frames(&mut store);
    for (frame, (tick, x, yaw)) in
        frames[1..4]
            .iter_mut()
            .zip([(107, 10., 0.), (108, 16., 90.), (109, 12., 60.)])
    {
        frame.tick = tick;
        let grenade = frame.projectiles.iter_mut().find(|e| e.flying).unwrap();
        grenade.position = [x, 0., 0.];
        grenade.angles = Some([0., yaw, 0.]);
    }
    let sample = |fps| {
        store
            .evaluate_snapshot(
                110.,
                &ReplayViewControl {
                    mode: Some(CameraMode::Pov),
                    shot: Some(super::ReplayShot {
                        start_tick: 100,
                        fps,
                        pov: None,
                    }),
                    ..Default::default()
                },
                &mut ReplayDecalCursor::default(),
            )
            .utilities
            .into_iter()
            .find(|p| p.flying)
            .unwrap()
    };
    // At 30 fps the observer misses packet 108, which contains the turn.
    let low = sample(30);
    let full = sample(64);
    assert_eq!(low.position, [11., 0., 0.]);
    assert_eq!(full.position, [16., 0., 0.]);
    near(low.angles.unwrap()[1], 30.);
    near(full.angles.unwrap()[1], 90.);
    assert_eq!(full.velocity, Some([-256., 0., 0.]));
    assert_eq!(low.velocity, full.velocity);
    near(low.age_sec, full.age_sec);
    assert_eq!(sample(30).position, low.position);
}

#[test]
fn pov_flight_never_pulls_a_grenade_from_the_previous_round() {
    let store = replay(ReplaySupplements {
        rounds: Some(vec![
            ReplayRound {
                start_tick: 100.0,
                end_tick: 107.0,
            },
            ReplayRound {
                start_tick: 108.0,
                end_tick: 148.0,
            },
        ]),
        ..Default::default()
    });
    let sample = |tick| {
        store.evaluate_snapshot(
            tick,
            &ReplayViewControl {
                mode: Some(CameraMode::Camera),
                ..Default::default()
            },
            &mut ReplayDecalCursor::default(),
        )
    };
    assert!(!sample(108.0).utilities.iter().any(|p| p.flying));
    assert_eq!(sample(110.0).utilities[2].position, [7.0, 3.0, 0.0]);
}

#[test]
fn rejects_invalid_projectile_flags_and_rotation() {
    let payload = payload();
    // Flight id 10, kind 11, owner 0, active with angles, then XYZ deltas.
    let start = payload
        .windows(10)
        .position(|bytes| bytes == [10, 0, 11, 0, 0, 0, 17, 96, 96, 0])
        .unwrap();
    let decode = |bytes: &[u8]| decode(&envelope(bytes), ReplaySupplements::default());
    for flags in [0x11 | 0x04, 0x11 | 0x20] {
        let mut invalid = payload.clone();
        invalid[start + 6] = flags;
        assert!(decode(&invalid).is_err());
    }
    for axis in 0..3 {
        let mut invalid = payload.clone();
        let offset = start + 10 + 2 * axis;
        invalid[offset..offset + 2].copy_from_slice(&i16::MAX.to_le_bytes());
        assert!(decode(&invalid).is_err());
    }
}

#[test]
fn rejects_malformed_envelopes_and_wire_sections() {
    let payload = payload();
    let good = envelope(&payload);
    for length in [0, 7, 15, 16, good.len() / 2, good.len() - 4, good.len() - 1] {
        assert!(
            decode(&good[..length], ReplaySupplements::default()).is_err(),
            "truncated envelope length {length}"
        );
    }
    for index in [0, 4, 6, 8, 11, 12] {
        let mut invalid = good.clone();
        invalid[index] ^= 0x80;
        assert!(decode(&invalid, ReplaySupplements::default()).is_err());
    }
    let mut previous_version = good.clone();
    previous_version[4] = 0x10;
    assert!(decode(&previous_version, ReplaySupplements::default()).is_err());
    let mut trailing = good.clone();
    trailing.extend_from_slice(&[0; 4]);
    assert!(decode(&trailing, ReplaySupplements::default()).is_err());
    for length in [1, 50, payload.len() / 2, payload.len() - 1] {
        assert!(decode(&envelope(&payload[..length]), ReplaySupplements::default()).is_err());
    }
    let mut malformed = payload.clone();
    let smoke_span = malformed
        .windows(7)
        .position(|bytes| bytes == [1, 0, 1, 0, 120, 0x81, 0])
        .unwrap();
    // Previous density 100 plus this residual wraps to zero.
    malformed[smoke_span + 4] = 156;
    assert!(decode(&envelope(&malformed), ReplaySupplements::default()).is_err());
    let mut trailing = payload;
    trailing.push(0);
    assert!(decode(&envelope(&trailing), ReplaySupplements::default()).is_err());
}

#[test]
fn decodes_recorded_pose_samples_after_motion() {
    let replay = replay(ReplaySupplements::default());
    let frames = &replay.data.replay.frames;
    assert_eq!(
        frames[1].players[0].pose.map(|pose| pose.materialize(
            &replay.data.replay.strings,
            &replay.data.replay.pose_samples
        )),
        Some(RenderPoseFrame {
            samples: vec![
                RenderPoseSample {
                    clip: "planted_start_e_rifle".to_owned(),
                    phase: 0x4000,
                    weight: u16::MAX,
                },
                RenderPoseSample {
                    clip: "ak47".to_owned(),
                    phase: u16::MAX,
                    weight: 1,
                },
            ],
            velocity: Some([250.0, -2048.0, 2047.9375]),
            body_yaw: None,
            aim: Some(RenderAim {
                yaw: 0x8100,
                pitch: 0x8000,
                weapon_drop: 197,
                crouch: 175,
            }),
            upper_body: vec![
                RenderPoseSample {
                    clip: "throw_underhand_grenade".to_owned(),
                    phase: 18_900,
                    weight: 135 * 257,
                },
                RenderPoseSample {
                    clip: "draw_karambit".to_owned(),
                    phase: 3072,
                    weight: 120 * 257,
                },
            ],
            fire: Some(RenderPoseSample {
                clip: "shoot_rifle".to_owned(),
                phase: 0x2000,
                weight: u16::MAX,
            }),
            jump: vec![],
            flinch: vec![],
        })
    );
    for (index, frame) in frames.iter().enumerate() {
        for player in &frame.players {
            assert_eq!(
                player.pose.is_none(),
                index != 1 || player.actor != 0,
                "frame {index} actor {}",
                player.actor
            );
        }
    }
}

#[test]
fn rejects_malformed_pose_samples() {
    type Mutation = (&'static str, fn(&mut Vec<u8>, usize));
    let payload = payload();
    let [clip_low, clip_high] = POSE_CLIP.to_le_bytes();
    let start = payload
        .windows(7)
        .position(|bytes| bytes == [0xe2, clip_low, clip_high, 0x00, 0x40, 0xff, 0xff])
        .unwrap();
    // Header, two base samples, velocity, AimCS, layer header, two actions and shot.
    let samples_end = start + 13;
    let layers = samples_end + 6 + 6;
    let end = layers + 1 + 3 * 6;
    let decode = |bytes: &[u8]| decode(&envelope(bytes), ReplaySupplements::default());

    let mut absent = payload.clone();
    absent[start] = 0;
    absent.drain(start + 1..end);
    let replay = decode(&absent).unwrap();
    assert!(replay.data.replay.frames[1].players[0].pose.is_none());

    let mut samples_only = payload.clone();
    samples_only[start] = 2;
    samples_only.drain(samples_end..end);
    let replay = decode(&samples_only).unwrap();
    let pose = replay.data.replay.frames[1].players[0].pose.unwrap();
    assert_eq!(pose.samples_len, 2);
    assert_eq!(pose.upper_body_len, 0);
    assert_eq!((pose.velocity, pose.aim, pose.fire), (None, None, None));

    let mut aim_only = payload.clone();
    aim_only[start] = 2 | 0x40;
    aim_only.drain(layers..end);
    aim_only.drain(samples_end..samples_end + 6);
    let pose = decode(&aim_only).unwrap().data.replay.frames[1].players[0]
        .pose
        .unwrap();
    assert_eq!(
        (pose.velocity, pose.aim, pose.fire),
        (
            None,
            Some(RenderAim {
                yaw: 0x8100,
                pitch: 0x8000,
                weapon_drop: 197,
                crouch: 175,
            }),
            None
        )
    );

    let mut actions_only = payload.clone();
    actions_only[layers] = 2;
    actions_only.drain(end - 6..end);
    let replay = decode(&actions_only).unwrap();
    let pose = replay.data.replay.frames[1].players[0].pose.unwrap();
    assert_eq!(pose.upper_body_len, 2);
    assert_eq!(pose.fire, None);

    let mut body_only = payload.clone();
    body_only[start] = 2 | 0x80;
    body_only.splice(samples_end..end, [0x40, 0xe0, 0xa6]);
    let replay = decode(&body_only).unwrap();
    let pose = replay.data.replay.frames[1].players[0].pose.unwrap();
    assert_eq!(pose.body_yaw, Some(-178.25));
    assert_eq!((pose.aim, pose.upper_body_len, pose.fire), (None, 0, None));

    let mut with_yaw = payload.clone();
    with_yaw[layers] |= 0x40;
    with_yaw.splice(end - 6..end - 6, 128_i16.to_le_bytes());
    let replay = decode(&with_yaw).unwrap();
    let pose = replay.data.replay.frames[1].players[0].pose.unwrap();
    assert_eq!(pose.body_yaw, Some(1.0));
    assert_eq!(pose.upper_body_len, 2);
    assert!(pose.fire.is_some());
    with_yaw[end - 6..end - 4].copy_from_slice(&i16::MAX.to_le_bytes());
    assert!(decode(&with_yaw).is_err());

    let mutations: &[Mutation] = &[
        ("count above the sample bound", |bytes, at| {
            bytes[at] = 0xe0 | 0x11;
        }),
        ("flags without samples", |bytes, at| bytes[at] = 0xe0),
        ("string index outside the table", |bytes, at| {
            bytes[at + 1..at + 3].copy_from_slice(&u16::MAX.to_le_bytes());
        }),
        ("clip outside the asset-name charset", |bytes, at| {
            bytes[at + 1..at + 3].copy_from_slice(&6u16.to_le_bytes());
        }),
        ("zero weight", |bytes, at| bytes[at + 5..at + 7].fill(0)),
        ("truncated sample", |bytes, at| bytes.truncate(at + 10)),
        ("empty layers", |bytes, at| bytes[at + 25] = 0),
        ("too many upper-body samples", |bytes, at| {
            bytes[at + 25] = 17;
        }),
        ("upper-body sample outside the string table", |bytes, at| {
            bytes[at + 26..at + 28].fill(255);
        }),
        ("upper-body weight above unity", |bytes, at| {
            bytes[at + 36..at + 38].fill(255);
        }),
        ("zero-weight upper-body sample", |bytes, at| {
            bytes[at + 30..at + 32].fill(0);
        }),
        ("truncated upper-body sample", |bytes, at| {
            bytes.truncate(at + 35);
        }),
        ("fire clip that is not a shooting clip", |bytes, at| {
            bytes[at + 38..at + 40].copy_from_slice(&POSE_CLIP.to_le_bytes());
        }),
        ("zero-weight fire sample", |bytes, at| {
            bytes[at + 42..at + 44].fill(0);
        }),
        ("truncated optional parts", |bytes, at| {
            bytes.truncate(at + 24);
        }),
    ];
    for (case, mutate) in mutations {
        let mut malformed = payload.clone();
        mutate(&mut malformed, start);
        assert!(decode(&malformed).is_err(), "{case}");
    }
}

#[test]
fn accepts_an_empty_match() {
    let replay = decode(&empty(), ReplaySupplements::default()).unwrap();
    assert_eq!(replay.tick_bounds(), (0.0, 0.0));
    let snapshot = snapshot(&replay, 17.5);
    assert_eq!(snapshot.tick, 17.5);
    assert_eq!(snapshot.server_time_sec, None);
    assert!(
        snapshot.players.is_empty() && snapshot.utilities.is_empty() && snapshot.events.is_empty()
    );
}

#[test]
fn sampled_eyes_follow_the_pawn_while_recoil_steps_at_the_packet_boundary() {
    use super::view::{Eye, Kick, View};
    let mut replay = replay(ReplaySupplements::default());
    let p = &mut edit_frames(&mut replay)[1].players[0];
    p.view = Some(Box::new(View {
        eyes: vec![Eye {
            offset: 2,
            position: [11.0, -3.0, 0.0],
            eye_z: 57.0,
            pitch: 2.0,
            yaw: 174.0,
        }]
        .into(),
        kicks: vec![
            Kick {
                time: 0,
                angles: [0.0; 5],
            },
            Kick {
                time: 1024,
                angles: [0.0; 5],
            },
            Kick {
                time: 1024,
                angles: [-1.0, -2.0, -3.0, -4.0, 0.0],
            },
            Kick {
                time: 1280,
                angles: [0.0; 5],
            },
        ]
        .into(),
    }));
    edit_frames(&mut replay)[2].players[0].pose = replay.data.replay.frames[1].players[0].pose;
    let before = snapshot(&replay, 111.999);
    assert_eq!(before.players[0].aim_punch, [0.0; 2]);
    let frame = snapshot(&replay, 112.0);
    let player = &frame.players[0];
    assert_eq!(player.position, [11.0, -3.0, 0.0]);
    assert_eq!(player.eye_offset_z, Some(57.0));
    assert_eq!(player.aim_punch, [-1., -2.]);
    assert_eq!(player.view_punch, [-3., -4., 0.]);
    assert_eq!(
        snapshot(&replay, 112.5).players[0].view_punch,
        [-1.5, -2., 0.]
    );
    let shot = super::ReplayShot {
        start_tick: 112,
        fps: 128,
        pov: None,
    };
    let mut history = Vec::new();
    replay.visit_pov_history(shot, &player.id, 113., 1. / 64., |tick, pawn| {
        history.push((tick, pawn.aim_punch, pawn.view_punch));
    });
    assert_eq!(
        history,
        [
            (112., [-1., -2.], [-3., -4., 0.]),
            (112.5, [-0.5, -1.], [-1.5, -2., 0.]),
        ]
    );
}

#[test]
fn pov_landing_follows_received_packets_across_seeks_and_does_not_move_the_body() {
    let mut replay = replay(ReplaySupplements::default());
    let frames = edit_frames(&mut replay);
    let mut pose = frames[1].players[0].pose.unwrap();
    for frame in frames {
        let falling = frame.tick < 124;
        let player = &mut frame.players[0];
        let flags = 16 | if falling { 2 } else { 1 };
        player.motion =
            super::motion::Motion::read(&mut super::wire::Reader(&[flags, 0, 0]), frame.tick)
                .unwrap();
        player.motion.eye_offset_z = Some(64.0);
        player.motion.pawn_entity = Some(9);
        player.duck = 0.0;
        pose.velocity = Some([0., 0., if falling { -285. } else { 0. }]);
        player.pose = Some(pose);
    }
    let mut control: super::ReplayPlaybackControl = serde_json::from_value(json!({
        "tick": 100.0, "rate": 1.0, "seekRevision": 1, "playing": false,
        "view": {"mode": "camera", "selectedPlayerId": "alpha",
            "shot": {"startTick": 100, "fps":30, "pov": {"cameraFov": 90.0, "viewmodelFov": 65.0, "flashAlpha":255}}}
    })).unwrap();
    let height = |replay: &NativeReplayStore, view: &ReplayViewControl, tick| {
        replay
            .evaluate_snapshot(tick, view, &mut ReplayDecalCursor::default())
            .players[0]
            .eye_offset_z
            .unwrap()
    };
    // Ground packet 124 arrives on capture frame 12, with 1/30 s already elapsed.
    let frame = |i: u32| 100.0 + f64::from(i) * 64.0 / 30.0;
    near(height(&replay, &control.view, 124.999), 64.0);
    for (i, dip) in [
        (14, 3.),
        (12, 4. / 9.),
        (13, 23. / 9.),
        (15, 23. / 9.),
        (16, 4. / 9.),
        (17, 0.),
    ] {
        near(height(&replay, &control.view, frame(i)), 64.0 - dip);
    }
    control.tick = frame(14);
    near(replay.observer_pose(&control).unwrap().z, 61.0);
    let mut follow = control.view.clone();
    follow.mode = Some(CameraMode::Follow);
    near(height(&replay, &follow, frame(14)), 64.0);
    let sample =
        |view| replay.evaluate_snapshot(frame(12), view, &mut ReplayDecalCursor::default());
    let pov = sample(&control.view);
    let third_person = sample(&follow);
    assert_eq!(pov.players[0].position, third_person.players[0].position);
    assert_eq!(
        pov.players[0].view_punch,
        third_person.players[0].view_punch
    );
    control.view.mode = Some(CameraMode::Pov);
    control.view.shot.as_mut().unwrap().fps = 60;
    near(height(&replay, &control.view, frame(12)), 64.0 - 1.0 / 18.0);
    control.view.shot.as_mut().unwrap().start_tick = 126;
    near(height(&replay, &control.view, 130.4), 61.0);
    edit_frames(&mut replay)[3].players[0].duck = 1.0;
    near(height(&replay, &control.view, 130.4), 64.0);
    edit_frames(&mut replay)[3].players[0].duck = 0.0;
    edit_frames(&mut replay)[2].players[0].motion.pawn_entity = Some(10);
    near(height(&replay, &control.view, 130.4), 64.0);
}

#[test]
fn converting_pov_to_free_preserves_the_displayed_pose_and_lens() {
    let replay = replay(ReplaySupplements::default());
    let mut control: super::ReplayPlaybackControl = serde_json::from_value(json!({
        "tick": 110.375, "rate": 1.0, "seekRevision": 1, "playing": false,
        "view": {"mode": "camera", "selectedPlayerId": "alpha",
            "shot": {"startTick": 100, "fps":60, "pov": {"cameraFov": 101.0, "viewmodelFov": 65.0, "flashAlpha":255}}}
    })).unwrap();
    let mut cursor = ReplayDecalCursor::default();
    let frame = replay.evaluate_snapshot(control.tick, &control.view, &mut cursor);
    let pose = replay.observer_pose(&control).unwrap();
    let observed =
        crate::scene::ReplayCameraPose::observer(&frame.players[0], frame.tick, frame.shot);
    assert_eq!(pose, observed);
    near(pose.fov, 101.0);
    control.view.live_pose = Some(crate::scene::ReplayCameraPose { roll: 32.0, ..pose });
    let encoded = serde_json::to_value(&control).unwrap();
    assert_eq!(encoded["view"]["livePose"]["roll"], 32.0);
    let updated: super::ReplayPlaybackControl = serde_json::from_value(encoded).unwrap();
    assert!(replay.observer_pose(&updated).is_none());
    let edited = replay.evaluate_snapshot(control.tick, &updated.view, &mut cursor);
    let camera = edited.camera_pose.unwrap();
    assert_eq!(camera.position, [pose.x, pose.y, pose.z]);
    near(camera.fov, pose.fov);
    let a = crate::scene::resolve_camera_sample(&camera);
    let b = crate::scene::resolve_camera_sample(&pose.sample());
    assert!(a.forward.dot(b.forward) > 0.99999);
    assert!(a.up.dot(b.up) < 0.95);
    control.view.live_pose = None;
    control.playing = true;
    assert!(replay.observer_pose(&control).is_none());
}
