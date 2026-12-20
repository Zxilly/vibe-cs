use super::*;

#[test]
fn rejects_invalid_dynamic_prop_tables() {
    let mut source = fixture();
    let props = source.fidelity.dynamic_props.as_mut().unwrap();
    props[1].states[0].interpolate = true;
    assert!(encode_binary_replay(&source).is_err());
    let mut source = fixture();
    let props = source.fidelity.dynamic_props.as_mut().unwrap();
    props[1].id = props[0].id;
    assert!(encode_binary_replay(&source).is_err());
    let mut source = fixture();
    source.fidelity.dynamic_props.as_mut().unwrap()[0].states[1].tick = 24;
    assert!(encode_binary_replay(&source).is_err());
}

#[test]
fn rejects_invalid_bullet_trace_tables() {
    let mut p = fixture();
    p.bullet_traces.swap(0, 1);
    assert!(encode_binary_replay(&p).is_err());
    p.bullet_traces.swap(0, 1);
    p.bullet_traces[0].end = p.bullet_traces[0].start;
    assert!(encode_binary_replay(&p).is_err());
    p.bullet_traces[0].end[0] = f32::NAN;
    assert!(encode_binary_replay(&p).is_err());
    p.bullet_traces[0].end[0] = 1.0;
    p.bullet_traces.last_mut().unwrap().tick = p.fidelity.end_tick + 1;
    assert!(encode_binary_replay(&p).is_err());
}

#[test]
fn rejects_invalid_he_detonation_tables() {
    let mut p = fixture();
    p.he_detonations.reverse();
    assert!(encode_binary_replay(&p).is_err());
    p.he_detonations[0] = p.he_detonations[1].clone();
    assert!(encode_binary_replay(&p).is_err());
    let mut p = fixture();
    p.he_detonations[1].position[0] = f64::NAN;
    assert!(encode_binary_replay(&p).is_err());
    p.he_detonations[1].position[0] = f64::MAX;
    assert!(encode_binary_replay(&p).is_err());
    p.he_detonations[1].position[0] = 0.;
    p.he_detonations[1].tick = 25;
    assert!(encode_binary_replay(&p).is_err());
}

#[test]
fn rejects_invalid_death_physics() {
    let mut replay = fixture();
    let evidence = replay.death_events[0].ragdoll.as_mut().unwrap();
    evidence.ragdoll_velocity = Some([f32::INFINITY, 0., 0.]);
    assert!(encode_binary_replay(&replay).is_err());

    let evidence = replay.death_events[0].ragdoll.as_mut().unwrap();
    evidence.ragdoll_velocity = None;
    evidence.force_is_direction = true;
    assert!(encode_binary_replay(&replay).is_err());

    replay.death_events[0]
        .ragdoll
        .as_mut()
        .unwrap()
        .ragdoll_force = Some([1., 0., 0.]);
    assert!(encode_binary_replay(&replay).is_ok());
    replay.death_events[0].attacker_player_id = None;
    assert!(encode_binary_replay(&replay).is_err());
}

#[test]
fn rejects_invalid_dropped_weapon_tracks() {
    let invalid = |change: fn(&mut ReplayDroppedWeapon)| {
        let mut replay = fixture();
        change(&mut replay.death_events[0].dropped_weapons[0]);
        assert!(encode_binary_replay(&replay).is_err());
    };
    invalid(|drop| drop.weapon_item = 49);
    invalid(|drop| drop.weapon_entity = 0xff_ffff);
    invalid(|drop| drop.weapon_entity = 4_899_169);
    invalid(|drop| drop.end_tick = Some(25));
    invalid(|drop| drop.end_tick = Some(13));
    invalid(|drop| drop.samples.clear());
    invalid(|drop| drop.samples[0].tick += 1);
    invalid(|drop| drop.samples[1].tick = drop.samples[0].tick);
    invalid(|drop| drop.samples[0].position[0] = f32::NAN);
    invalid(|drop| drop.samples[0].angles[1] = -181.);
    let mut replay = fixture();
    let drops = &mut replay.death_events[0].dropped_weapons;
    let mut fourth = drops[2].clone();
    fourth.weapon_entity += 1;
    drops.push(fourth);
    assert!(encode_binary_replay(&replay).is_err());
    replay.death_events[0].dropped_weapons.clear();
    assert!(encode_binary_replay(&replay).is_ok());
}

#[test]
fn rejects_non_finite_firing_geometry() {
    let mut source = fixture();
    source.frames[1].weapon_fires[0].ray.as_mut().unwrap().yaw = f32::NAN;
    assert!(encode_binary_replay(&source).is_err());
}

#[test]
fn rejects_out_of_bucket_and_unidentified_weapon_fires() {
    for (tick, player_id) in [
        (8, "76561198000000001"),
        (17, "76561198000000001"),
        (10, "unknown"),
    ] {
        let mut source = fixture();
        source.frames[1].weapon_fires[0].tick = tick;
        source.frames[1].weapon_fires[0].player_id = player_id.to_owned();
        assert!(encode_binary_replay(&source).is_err());
    }
}

#[test]
fn v18_contains_one_versioned_compressed_envelope() {
    let bytes = encode_binary_replay(&fixture()).unwrap();
    assert_eq!(&bytes[..8], b"ARPL\x12\0\x01\0");
    let expected = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let payload = {
        let mut out = Vec::with_capacity(expected + 1);
        let mut decoder = flate2::Decompress::new(true);
        assert_eq!(
            decoder
                .decompress_vec(&bytes[16..], &mut out, flate2::FlushDecompress::Finish)
                .unwrap(),
            flate2::Status::StreamEnd
        );
        out
    };
    assert_eq!(payload.len(), expected);
    assert_eq!(
        crc32fast::hash(&payload),
        u32::from_le_bytes(bytes[12..16].try_into().unwrap())
    );
    assert_eq!(
        payload
            .windows(17)
            .filter(|bytes| *bytes == b"76561198000000001")
            .count(),
        1,
        "identity reused by owner references"
    );
}

#[test]
fn ct_defuse_kit_is_encoded_in_the_shared_inventory_palette() {
    use std::io::Read;

    let mut replay = fixture();
    let ct = &mut replay.frames[0].players[1];
    assert_eq!(ct.side, Some(ReplaySide::Ct));
    let inventory = ReplayInventory {
        weapons: vec![ReplayInventoryItem {
            item: 55,
            active: false,
            attributes: Vec::new(),
            name: None,
        }],
        glove: None,
        mesh_group_mask: None,
    };
    let encoded_inventory = serde_json::to_vec(&inventory).unwrap();
    ct.inventory = Some(inventory.into());

    let wire = encode_binary_replay(&replay).unwrap();
    let mut payload = Vec::new();
    flate2::read::ZlibDecoder::new(&wire[16..])
        .read_to_end(&mut payload)
        .unwrap();
    assert!(
        payload
            .windows(encoded_inventory.len())
            .any(|bytes| bytes == encoded_inventory)
    );
}

#[test]
fn rejects_untrusted_pose_and_identity_changes() {
    let mut replay = fixture();
    replay.frames[1].players[0].pitch = f64::NAN;
    assert!(encode_binary_replay(&replay).is_err());
    let mut replay = fixture();
    replay.frames[1].players[0].team = "T".to_owned();
    assert!(encode_binary_replay(&replay).is_err());
    let mut replay = fixture();
    replay.frames[1].players[0].name = "changed".to_owned();
    assert!(encode_binary_replay(&replay).is_err());
    let mut replay = fixture();
    replay.frames[1].tick = 8;
    assert!(encode_binary_replay(&replay).is_err());
}

#[test]
fn rejects_out_of_range_crouch_paint_and_flames() {
    let mut replay = fixture();
    replay.frames[1].players[0].duck = 1.5;
    assert!(encode_binary_replay(&replay).is_err());
    let mut replay = fixture();
    replay.frames[1].players[0].duck = f32::NAN;
    assert!(encode_binary_replay(&replay).is_err());
    let mut replay = fixture();
    replay.frames[1].players[0].weapon_paint = Some(ReplayPaint {
        kit: 724,
        seed: 1,
        wear: f32::NAN,
    });
    assert!(encode_binary_replay(&replay).is_err());
    let mut replay = fixture();
    replay.frames[1].projectiles[1].flames = vec![[0.0; 3]; REPLAY_MAX_FLAMES + 1];
    assert!(encode_binary_replay(&replay).is_err());
    let mut replay = fixture();
    replay.frames[1].projectiles[1].flames[0][2] = f64::INFINITY;
    assert!(encode_binary_replay(&replay).is_err());
}

#[test]
fn accepts_one_weighted_run_per_cell_and_rejects_zero_density() {
    let mut replay = fixture();
    let cells = (0..32_768u16)
        .flat_map(|cell| {
            let [lo, hi] = cell.to_le_bytes();
            [lo, hi, 1, 0, 255]
        })
        .collect();
    replay.frames[1].projectiles[0].smoke_field = Some(
        [ReplaySmokeKeyframe {
            tick: 16,
            server_tick: 980,
            cells,
        }]
        .into(),
    );
    assert!(encode_binary_replay(&replay).is_ok());
    replay.frames[1].projectiles[0].smoke_field = Some(
        [ReplaySmokeKeyframe {
            tick: 16,
            server_tick: 980,
            cells: vec![0, 0, 1, 0, 0],
        }]
        .into(),
    );
    assert!(encode_binary_replay(&replay).is_err());
}

#[test]
fn only_flying_projectiles_can_have_signed_source_angles() {
    let mut replay = fixture();
    replay.frames[0].projectiles[0].angles = Some([180.0, -180.0, 0.0]);
    assert!(encode_binary_replay(&replay).is_ok());
    for value in [180.5, -181.0, f32::NAN, f32::INFINITY] {
        replay.frames[0].projectiles[0].angles = Some([0.0, value, 0.0]);
        assert!(encode_binary_replay(&replay).is_err());
    }
    replay.frames[0].projectiles[0].angles = None;
    assert!(encode_binary_replay(&replay).is_ok());
    replay.frames[1].projectiles[0].angles = Some([0.0; 3]);
    assert!(encode_binary_replay(&replay).is_err());
}

#[test]
fn accepts_smoke_color_only_on_smoke_effects() {
    let mut replay = fixture();
    replay.frames[1].projectiles[0].smoke_field = None;
    assert!(encode_binary_replay(&replay).is_ok());
    replay.frames[1].projectiles[1].smoke_color = Some([180, 129, 50]);
    assert!(encode_binary_replay(&replay).is_err());
    replay.frames[1].projectiles[1].smoke_color = None;
    replay.frames[0].projectiles[0].smoke_color = Some([180, 129, 50]);
    assert!(encode_binary_replay(&replay).is_err());
}

#[test]
#[ignore = "explicit cross-language fixture regeneration"]
fn export_v18_browser_fixture() {
    std::fs::write(
        std::env::var("VIBE_ARPL_FIXTURE").unwrap(),
        encode_binary_replay(&fixture()).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "requires the Cologne Mirage replay_probe JSON and an output location"]
fn export_real_v18_for_browser() {
    use sha2::{Digest, Sha256};

    const V11_WIRE_BYTES: usize = 31_091_022;
    let replay: ReplayArtifact = serde_json::from_slice(
        &std::fs::read(std::env::var("VIBE_DENSE_REPLAY_JSON").unwrap()).unwrap(),
    )
    .unwrap();
    assert!(
        replay
            .frames
            .iter()
            .flat_map(|frame| &frame.projectiles)
            .any(|effect| {
                effect
                    .smoke_field
                    .as_ref()
                    .is_some_and(|runs| !runs.is_empty())
            })
    );
    let mut fire_hash = Sha256::new();
    let mut fire_count = 0;
    let mut silenced = 0;
    let mut fire_handles = 0;
    for fire in replay.frames.iter().flat_map(|frame| &frame.weapon_fires) {
        fire_hash.update(u32::try_from(fire.tick).unwrap().to_le_bytes());
        fire_hash.update(fire.player_id.parse::<u64>().unwrap().to_le_bytes());
        fire_hash.update(fire.weapon_item.to_le_bytes());
        fire_count += 1;
        silenced += usize::from(fire.silenced);
        fire_handles += usize::from(fire.weapon_entity.is_some());
    }
    let mut trace_hash = Sha256::new();
    for trace in &replay.bullet_traces {
        trace_hash.update(u32::try_from(trace.tick).unwrap().to_le_bytes());
        for value in trace.start.into_iter().chain(trace.end) {
            trace_hash.update(value.to_bits().to_le_bytes());
        }
    }
    let fire_hash = hex::encode(fire_hash.finalize());
    let trace_hash = hex::encode(trace_hash.finalize());
    assert_eq!(fire_count, 1_990);
    assert_eq!(replay.bullet_traces.len(), 349);
    assert_eq!(
        fire_hash,
        "475d765f3a0a7381eb976a3d804561593648560d84257f405fbf749cb6e30c28"
    );
    assert_eq!(
        trace_hash,
        "01cb038262adafbadc2b1267d7e76792fee4f7e3fac5a70ddc2ee0dc22641171"
    );
    eprintln!(
        "fire={fire_count} silenced={silenced} fire_handles={fire_handles} sha256={fire_hash}; traces=349 sha256={trace_hash}"
    );

    let (mut scoped, mut ammo, mut aim, mut switches) = (0, 0, 0, 0);
    let mut zoom = [0; 3];
    let mut previous = HashMap::new();
    let mut flash = Vec::new();
    for frame in &replay.frames {
        for player in &frame.players {
            let motion = player.motion.expect("dense motion");
            scoped += usize::from(motion.scoped);
            zoom[usize::from(motion.zoom_level)] += 1;
            ammo += usize::from(motion.active_weapon_ammo.is_some());
            aim += usize::from(motion.aim_punch_pitch != 0.0 || motion.aim_punch_yaw != 0.0);
            let entity = motion.active_weapon_entity;
            let prior = previous.insert(player.id.as_str(), entity).flatten();
            switches += usize::from(prior.is_some() && entity.is_some() && prior != entity);
            if player.name == "karrigan" && (2865..=2906).contains(&frame.tick) {
                flash.push((
                    frame.tick,
                    motion.flash_onset_tick,
                    motion.flash_remaining,
                    motion.flash_max_alpha,
                ));
            }
        }
    }
    assert!(scoped > 0 && zoom[1] > 0 && zoom[2] > 0 && ammo > 0 && aim > 0 && switches > 0);
    let onset = flash.iter().find(|(tick, ..)| *tick == 2869).unwrap();
    assert_eq!(
        (onset.1, onset.3.to_bits()),
        (Some(2869), 255.0_f32.to_bits())
    );
    assert!((onset.2 - 4.980_341).abs() < 0.000_01);
    for &(tick, epoch, remaining, _) in flash.iter().filter(|(tick, ..)| *tick > 2869) {
        assert_eq!(epoch, Some(2869));
        let elapsed = f32::from(u16::try_from(tick - 2869).unwrap()) / 64.0;
        assert!((remaining - (onset.2 - elapsed)).abs() < 0.000_01);
    }
    eprintln!(
        "actor samples: scoped={scoped} zoom1={} zoom2={} non_null_ammo={ammo} weapon_switches={switches} aim_nonzero={aim}",
        zoom[1], zoom[2]
    );
    eprintln!("karrigan flash (tick, onset, remaining, max_alpha): {flash:?}");
    let death_hitgroups = replay
        .death_events
        .iter()
        .filter(|event| event.hitgroup.is_some())
        .count();
    let headshots = replay
        .death_events
        .iter()
        .filter(|event| event.headshot)
        .count();
    let grenade_strengths = replay
        .grenade_throw_events
        .iter()
        .filter(|event| event.strength.is_some())
        .count();
    assert_eq!(
        (
            replay.hurt_events.len(),
            replay.death_events.len(),
            replay.grenade_throw_events.len()
        ),
        (491, 134, 453)
    );
    assert_eq!(
        (death_hitgroups, headshots, grenade_strengths),
        (134, 69, 453)
    );
    eprintln!(
        "hurt=491 death=134 known_death_hitgroups={death_hitgroups} headshots={headshots} grenade_throws=453 known_grenade_strengths={grenade_strengths}"
    );

    let bytes = encode_binary_replay(&payload(replay)).unwrap();
    let inflated = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    eprintln!(
        "ARPL v18 wire={} inflated={inflated}; v11 wire baseline={V11_WIRE_BYTES}",
        bytes.len()
    );
    assert!(bytes.len() * 100 <= V11_WIRE_BYTES * 115);
    assert!((inflated as usize) < MAX_BYTES);
    std::fs::write(std::env::var("VIBE_DENSE_REPLAY_BINARY").unwrap(), bytes).unwrap();
}
