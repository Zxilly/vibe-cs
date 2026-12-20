use super::*;

#[test]
fn button_mask_matches_demoparser_buttonmap_contract() {
    use demoparser::maps::BUTTONMAP;

    let check = |name: &str, pred: fn(&vibe_cs_domain::ReplayInputState) -> bool| {
        let bit = *BUTTONMAP
            .get(name)
            .unwrap_or_else(|| panic!("missing BUTTONMAP entry {name}"));
        let state = input_from_mask(bit);
        assert!(
            pred(&state),
            "BUTTONMAP[{name}] ({bit:#x}) did not set expected field"
        );
    };
    check("FIRE", |s| s.fire);
    check("JUMP", |s| s.jump);
    check("DUCK", |s| s.crouch);
    check("FORWARD", |s| s.forward);
    check("BACK", |s| s.backward);
    check("LEFT", |s| s.left);
    check("RIGHT", |s| s.right);
    check("RIGHTCLICK", |s| s.secondary_fire);
    check("RELOAD", |s| s.reload);
    check("WALK", |s| s.walk);

    // Bits 17 (IN_JOYAUTOSPRINT) and 18 must NOT set `walk`.
    assert!(!input_from_mask(1 << 17).walk);
    assert!(!input_from_mask(1 << 18).walk);
}

#[test]
fn decode_equipment_matches_demoparser_word_stream_contract() {
    let kit_bits = 1440.0_f32.to_bits();
    let seed_bits = 572.0_f32.to_bits();
    let wear_bits = 0.125_f32.to_bits();
    let name_bytes: Vec<u32> = b"NiKo".iter().map(|&b| u32::from(b)).collect();
    // Header: [present=1, mask_lo=0x22, mask_hi=0x01] -> mesh_group_mask = 0x100000022
    // Item 1: AK-47 (item=7, flags=1 active, 3 attrs, 4-byte name)
    // Item 2: Glove (item=5030, flags=2 glove, 1 attr, 0-byte name)
    let mut words = vec![
        1,
        0x22,
        0x01,
        7,
        1,
        3,
        u32::try_from(name_bytes.len()).unwrap(),
        6,
        kit_bits,
        7,
        seed_bits,
        8,
        wear_bits,
    ];
    words.extend(name_bytes);
    words.extend([5030, 2, 1, 0, 6, 10037.0_f32.to_bits()]);

    let inv = decode_equipment(&words).expect("decoded equipment");
    assert_eq!(inv.mesh_group_mask.as_deref(), Some("100000022"));
    assert_eq!(inv.weapons.len(), 1);
    let ak = &inv.weapons[0];
    assert_eq!(ak.item, 7);
    assert!(ak.active);
    assert_eq!(ak.name.as_deref(), Some("NiKo"));
    let paint = ak.paint().expect("AK paint");
    assert_eq!(paint.kit, 1440);
    assert_eq!(paint.seed, 572);
    assert!((paint.wear - 0.125).abs() < 1e-6);
    let glove = inv.glove.as_ref().expect("glove");
    assert_eq!(glove.item, 5030);
    assert_eq!(glove.attributes, vec![[6, 10037.0_f32.to_bits()]]);
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR and the Cologne final Mirage demo"]
fn mirage_combat_packets_at_palace() {
    const VISIBLE: [(u64, &str); 4] = [
        (76_561_197_960_690_195, "FalleN"),
        (76_561_198_058_500_492, "KSCERATO"),
        (76_561_198_134_401_925, "YEKINDAR"),
        (76_561_197_996_678_278, "TeSeS"),
    ];
    let directory = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let bytes = std::fs::read(directory.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
    let ticks = demoparser::first_pass::frameparser::FrameParser::packet_ticks(&bytes, 2_000_000)
        .unwrap()
        .into_iter()
        .filter(|tick| (47280..=47800).contains(tick))
        .map(|tick| u64::try_from(tick).unwrap())
        .collect::<Vec<_>>();
    let sample = read_player_snapshots(
        &bytes,
        &ticks,
        &[],
        &ParseCancellation::default(),
        8192,
        64.,
    )
    .unwrap();
    assert_eq!(
        sample
            .combat
            .death
            .iter()
            .map(|death| death.tick)
            .collect::<Vec<_>>(),
        [47281, 47335, 47770],
    );
    for death in &sample.combat.death {
        println!("{death:?}");
        let physics = death.ragdoll.as_ref().expect("killing-packet evidence");
        let player = death.victim_player_id.parse::<u64>().unwrap();
        let victim = sample
            .players
            .iter()
            .find(|row| row.tick == death.tick && row.steam_id == player)
            .unwrap();
        assert_eq!(physics.victim_position.map(f64::from), victim.position);
        assert!(physics.ragdoll_origin.is_some());
        assert!(physics.ragdoll_velocity.is_some());
        assert!(physics.ragdoll_force.is_some() && !physics.force_is_direction);
        assert!(physics.death_yaw.is_some());
        assert!(physics.death_pose.is_none() && physics.death_frame.is_none());
    }
    for hurt in &sample.combat.hurt {
        println!("{hurt:?}");
    }
    for fire in &sample.fires {
        if (47400..=47800).contains(&fire.tick) {
            println!("{fire:?}");
        }
    }
    for row in &sample.players {
        let Some((_, name)) = VISIBLE.iter().find(|(id, _)| *id == row.steam_id) else {
            continue;
        };
        println!(
            "{} {} {} alive={} hp={} pos={:?} yaw={} pitch={} duck={} item={:?} active={:?} flash={}",
            row.tick,
            name,
            row.side.as_str(),
            row.life_state == 0 && row.health > 0,
            row.health,
            row.position,
            row.yaw,
            row.pitch,
            row.duck,
            row.weapon_item,
            row.motion.active_weapon_entity,
            row.motion.flash_remaining,
        );
    }
    let before = sample
        .players
        .iter()
        .find(|row| row.tick == 47769 && row.steam_id == VISIBLE[3].0)
        .unwrap();
    let killed = sample
        .players
        .iter()
        .find(|row| row.tick == 47770 && row.steam_id == VISIBLE[3].0)
        .unwrap();
    assert_eq!(
        (
            before.health,
            before.weapon_item,
            before.motion.flash_remaining
        ),
        (79, Some(16), 0.0)
    );
    assert_eq!(
        (
            killed.health,
            killed.weapon_item,
            killed.motion.flash_remaining
        ),
        (0, None, 0.0)
    );
    assert!(
        sample
            .combat
            .hurt
            .iter()
            .any(|hurt| hurt.tick == 47770 && hurt.headshot && hurt.damage == 142)
    );
    let native = sample
        .combat
        .death
        .last()
        .unwrap()
        .ragdoll
        .as_ref()
        .unwrap();
    assert_eq!(
        native.ragdoll_origin,
        Some([-500.15933, -1324.3193, -159.96875])
    );
    assert_eq!(
        native.ragdoll_force,
        Some([29854.664, -9045.922, 557.04205])
    );
    assert_eq!(native.force_bone, Some(7));
    assert_eq!(
        native
            .impact_position
            .map(|position| position.map(f32::to_bits)),
        Some([-510.427_f32, -1321.5416, -100.67411].map(f32::to_bits))
    );
    assert_eq!(
        native
            .ragdoll_velocity
            .map(|velocity| velocity.map(f32::to_bits)),
        Some([-20.484_375_f32, -65.640_625, 0.0].map(f32::to_bits))
    );
    assert_eq!(
        native.death_yaw.map(f32::to_bits),
        Some(159.96875_f32.to_bits())
    );
    let death = sample.combat.death.last().unwrap();
    assert_eq!(death.hitgroup, Some(1));
    let [drop, he] = death.dropped_weapons.as_slice() else {
        panic!("expected one M4A4 and one HE despite the repeated grenade slot");
    };
    assert_eq!((he.weapon_item, he.weapon_entity), (44, 6_684_738));
    assert_eq!(he.end_tick, None);
    assert_eq!(he.samples[0].tick, death.tick);
    assert_eq!(he.samples[0].position, [-500.3125, -1324.8438, -118.4375]);
    assert_eq!(he.samples.last().unwrap().tick, 47800);
    assert_eq!((drop.weapon_item, drop.weapon_entity), (16, 10_043_655));
    assert_eq!(drop.end_tick, None);
    assert_eq!(drop.samples[0].tick, death.tick);
    assert_eq!(drop.samples[0].position, [-494.6875, -1322.625, -114.84375]);
    assert_eq!(
        drop.samples[0].angles,
        [3.701_019_3, 162.316_83, 0.504_684_45]
    );
    assert_eq!(drop.samples.last().unwrap().tick, 47800);
    let json = serde_json::to_vec(death).unwrap();
    assert_eq!(
        serde_json::from_slice::<vibe_cs_domain::ReplayDeathEvent>(&json).unwrap(),
        *death
    );
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR and the Cologne final Mirage demo"]
fn mirage_equipment_keeps_definition_ids_from_live_entities() {
    let directory = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let bytes = std::fs::read(directory.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
    let ticks = select_snapshot_ticks(&bytes, &[1733, 7500]).unwrap();
    let sample = read_player_snapshots(
        &bytes,
        &ticks,
        &[],
        &ParseCancellation::default(),
        1024,
        64.,
    )
    .unwrap();
    assert!(sample.traces.iter().any(|trace| trace.tick == 2598
        && trace.start.map(f32::to_bits)
            == [-715.70154, -2114.8218, -133.29039].map(f32::to_bits)
        && trace.end.map(f32::to_bits) == [-606.5158, -352.62085, -104.38927].map(f32::to_bits)));
    let samples = sample.players;
    let equipment = samples
        .iter()
        .filter_map(|sample| sample.inventory.as_ref())
        .collect::<Vec<_>>();
    let attributes = equipment
        .iter()
        .flat_map(|look| &look.weapons)
        .flat_map(|weapon| &weapon.attributes);
    assert!(attributes.clone().any(|&pair| pair == [113, 5342]));
    assert!(attributes.clone().any(|&pair| pair == [299, 24]));
    assert!(attributes.clone().any(|&pair| pair == [80, 10_343]));
    assert!(equipment.iter().any(|look| {
        look.weapons
            .iter()
            .any(|weapon| !weapon.active && weapon.paint().is_some())
    }));
    assert!(
        equipment
            .iter()
            .any(|look| look.mesh_group_mask.as_deref() == Some("2"))
    );
    assert!(
        equipment.iter().any(|look| look.glove.as_ref().is_some_and(
            |glove| glove.item == 5034 && glove.attributes.contains(&[6, 1440.0_f32.to_bits()])
        ))
    );
}

fn packets(ticks: &[u8]) -> Vec<u8> {
    let mut bytes = b"PBDEMS2\0".to_vec();
    bytes.resize(16, 0);
    for tick in ticks {
        bytes.extend([7, *tick, 1, 0]);
    }
    bytes.extend([0, 100, 0]);
    bytes
}

#[test]
fn nominal_ticks_align_to_real_packets_and_large_holes_stay_explicit() {
    assert_eq!(
        select_snapshot_ticks(&packets(&[10, 12]), &[10, 11, 12]).unwrap(),
        [10, 12]
    );
    assert!(select_snapshot_ticks(&packets(&[10, 90]), &[10, 50, 90]).is_err());
}

#[test]
fn dense_selection_uses_every_recorded_tick_inside_overlapping_ranges() {
    let mut request = vibe_cs_domain::ReplayRequest {
        demo_id: uuid::Uuid::nil(),
        input: vibe_cs_domain::AnalysisInputFingerprint {
            sha256: "a".repeat(64),
            size: 100,
        },
        tick_rate: 64.0,
        verified_total_ticks: 25,
        roster: Vec::new(),
        rounds: vec![[10, 16]],
        highlights: vec![[15, 19]],
        event_ticks: vec![11, 13, 23],
        utility_events: Vec::new(),
    };
    let bytes = packets(&[9, 10, 12, 13, 14, 15, 16, 17, 18, 19, 20, 23, 24]);
    let cancellation = ParseCancellation::default();
    assert_eq!(
        select_dense_ticks(&bytes, &request, 10, &cancellation)
            .unwrap()
            .samples,
        [10, 12, 13, 14, 15, 16, 17, 18, 19, 23]
    );
    request.highlights = vec![[20, 26]];
    assert!(select_dense_ticks(&bytes, &request, 10, &cancellation).is_err());
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR and the Cologne final Inferno demo"]
fn inferno_recorded_pose_matches_packet_phase() {
    let directory = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let bytes = std::fs::read(directory.join("furia-vs-falcons-m3-inferno.dem")).unwrap();
    let ticks = (73642..=73802).collect::<Vec<_>>();
    let sample = read_player_snapshots(
        &bytes,
        &ticks,
        &[],
        &ParseCancellation::default(),
        2048,
        64.,
    )
    .unwrap();
    let pose = |tick| {
        sample
            .players
            .iter()
            .find(|p| p.tick == tick && p.steam_id == 76_561_198_041_683_378)
            .unwrap()
            .pose
            .as_ref()
            .unwrap()
    };
    let living = sample
        .players
        .iter()
        .filter(|p| p.life_state == 0 && p.health > 0);
    println!(
        "recorded pose coverage {}/{}",
        living.clone().filter(|p| p.pose.is_some()).count(),
        living.count()
    );
    assert_eq!(
        pose(73722).aim,
        Some(vibe_cs_domain::ReplayAim {
            yaw: 32768,
            pitch: 32577,
            weapon_drop: 146,
            crouch: 0,
        })
    );
    assert!(pose(73722).fire.is_none());
    let planted = &pose(73722).samples;
    assert_eq!(planted.len(), 2);
    assert_eq!(planted[0].clip, "planted_start_w_rifle");
    assert_eq!(planted[0].phase, 21121);
    assert_eq!(planted[1].clip, "planted_slow_w2e_rifle");
    assert_eq!(planted[1].phase, 1920);
    assert_eq!(
        pose(73802).aim,
        Some(vibe_cs_domain::ReplayAim {
            yaw: 32768,
            pitch: 32399,
            weapon_drop: 197,
            crouch: 0,
        })
    );
    let fire = pose(73802).fire.as_ref().unwrap();
    assert_eq!(fire.clip, "shoot_ak");
    assert_eq!(fire.phase, 46745);
    let run = &pose(73802).samples;
    assert_eq!(
        run.iter().map(|s| s.clip.as_str()).collect::<Vec<_>>(),
        ["walk_e_rifle", "run_e_rifle", "run_ne_rifle"]
    );
    assert!(run.iter().all(|s| s.phase == 28094));
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR and the Cologne final Inferno demo"]
fn inferno_spectator_packet_clock_survives_sparse_sampling() {
    let directory = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let bytes = std::fs::read(directory.join("furia-vs-falcons-m3-inferno.dem")).unwrap();
    let ticks = [
        78_660, 78_664, 78_764, 78_768, 78_771, 78_775, 78_820, 78_824,
    ];
    let captured =
        read_player_snapshots(&bytes, &ticks, &[], &ParseCancellation::default(), 512, 64.)
            .unwrap();
    let at = |tick| {
        captured
            .players
            .iter()
            .find(|p| p.tick == tick && p.steam_id == 76_561_198_041_683_378)
            .unwrap()
    };
    let ready = at(78_660);
    assert_eq!(ready.motion.aim_punch_pitch, 0.);
    assert_eq!(ready.motion.view_punch, None);
    let eyes = &ready.view.as_ref().expect("intervening eye packets").eyes;
    assert_eq!(eyes.len(), 3);
    let eye = &eyes[1];
    assert_eq!(eye.offset, 2);
    assert!((eye.position[2] + eye.eye_z - 239.9375).abs() < 0.001);
    assert!((eye.yaw + 98.27957).abs() < 0.001);
    let burst = &at(78_764).view.as_ref().unwrap().kicks;
    assert_eq!(burst[0].time, 256);
    assert_eq!(burst[0].angles, [0.; 5]);
    assert_eq!(burst[1].time, 256);
    assert!((burst[1].angles[2] + 1.09932).abs() < 0.001);
    let hit = at(78_820);
    assert!(hit.view.as_ref().unwrap().valid());
    assert!(hit.motion.aim_punch_pitch < -4.0);
    assert!(
        captured
            .players
            .iter()
            .all(|s| s.view.as_ref().is_none_or(|v| v.valid()))
    );
}
