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
#[ignore = "requires VIBE_REPLAY_V17_BIN from the Cologne Mirage replay"]
fn real_mirage_smoke_matches_source_keyframes() {
    let data = std::fs::read(std::env::var_os("VIBE_REPLAY_V17_BIN").unwrap()).unwrap();
    let store = decode(&data, ReplaySupplements::default()).unwrap();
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
    assert_eq!(count, 26_586);
    assert_eq!(hash.sum(), 0x1306_eea1);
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
    assert_eq!(player.weapon_switch_tick, Some(95.0));
    assert_eq!(player.viewmodel_offset, Some([1.25, -0.5, -1.75]));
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
    near(smoke.smoke_color.unwrap()[1], 128.0_f32 / 255.0);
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
fn deploy_uses_packet_tick_without_leaking_next_health_or_flash() {
    let mut replay = replay(ReplaySupplements::default());
    let next = &mut edit_frames(&mut replay)[2].players[0];
    next.motion.weapon_entity = Some(0x4108);
    next.motion.weapon_switch_tick = Some(111);
    next.health = 7;
    let before = &snapshot(&replay, 110.99).players[0];
    let draw = &snapshot(&replay, 111.0).players[0];
    assert_eq!(before.active_weapon_entity, Some(0x4107));
    assert_eq!(draw.active_weapon_entity, Some(0x4108));
    assert_eq!(draw.weapon_switch_tick, Some(111.0));
    assert_eq!(draw.health, before.health);
    assert_eq!(draw.flash_remaining, 0.0);
    assert_eq!(snapshot(&replay, 116.0).players[0].health, 7);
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
    assert_eq!(player.flash_capture_onset_tick, Some(114.0));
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
    assert!(snapshot(&replay, 115.0).dropped_weapons.is_empty());
    assert_eq!(snapshot(&replay, 116.0).dropped_weapons.len(), 1);
    assert!(snapshot(&replay, 141.0).dropped_weapons.is_empty());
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
            aim: Some(RenderAim {
                yaw: 0x8100,
                pitch: 0x8000,
                weapon_drop: 197
            }),
            fire: Some(RenderPoseSample {
                clip: "shoot_rifle".to_owned(),
                phase: 0x2000,
                weight: u16::MAX,
            }),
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
    // Header, two six-byte samples, velocity, AimCS and shooting sample.
    let samples_end = start + 13;
    let end = samples_end + 6 + 5 + 6;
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
    assert_eq!((pose.velocity, pose.aim, pose.fire), (None, None, None));

    let mut aim_only = payload.clone();
    aim_only[start] = 2 | 0x40;
    aim_only.drain(end - 6..end);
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
                weapon_drop: 197
            }),
            None
        )
    );

    let mutations: [Mutation; 9] = [
        ("count above the sample bound", |bytes, at| {
            bytes[at] = 0xe0 | 0x11;
        }),
        ("flags without samples", |bytes, at| bytes[at] = 0xe0),
        ("string index outside the table", |bytes, at| {
            bytes[at + 1..at + 3].copy_from_slice(&18u16.to_le_bytes());
        }),
        ("clip outside the asset-name charset", |bytes, at| {
            bytes[at + 1..at + 3].copy_from_slice(&6u16.to_le_bytes());
        }),
        ("zero weight", |bytes, at| bytes[at + 5..at + 7].fill(0)),
        ("truncated sample", |bytes, at| bytes.truncate(at + 10)),
        ("fire clip that is not a shooting clip", |bytes, at| {
            bytes[at + 24..at + 26].copy_from_slice(&POSE_CLIP.to_le_bytes());
        }),
        ("zero-weight fire sample", |bytes, at| {
            bytes[at + 28..at + 30].fill(0);
        }),
        ("truncated optional parts", |bytes, at| {
            bytes.truncate(at + 23);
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
