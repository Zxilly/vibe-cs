use std::path::PathBuf;

use uuid::Uuid;
use vibe_cs_domain::{RoundReplayRequest, RoundReplayRosterPlayer};

use super::extract_round_replay;
use crate::{DemoError, ParseCancellation};

fn request() -> RoundReplayRequest {
    RoundReplayRequest {
        producer_run_id: Uuid::new_v4(),
        demo_id: Uuid::new_v4(),
        input_sha256: "0".repeat(64),
        input_size: 16,
        round: 1,
        start_tick: 100,
        end_tick: 132,
        verified_total_ticks: 200,
        tick_rate: 64.0,
        event_ticks: vec![116],
        roster: (0..10)
            .map(|index| RoundReplayRosterPlayer {
                steam_id: format!("7656119800000000{index}"),
                name: format!("Player {index}"),
                team: if index < 5 { "A" } else { "B" }.to_owned(),
                side: if index < 5 { "T" } else { "CT" }.to_owned(),
            })
            .collect(),
    }
}

#[test]
fn selected_round_replay_rejects_event_ticks_outside_the_exact_round_before_io() {
    let mut request = request();
    request.event_ticks.push(133);

    let error = extract_round_replay(
        PathBuf::from("missing.dem"),
        &request,
        &ParseCancellation::default(),
    )
    .expect_err("an out-of-round event tick must fail closed");

    assert!(matches!(error, DemoError::Parse(message) if message.contains("event tick")));
}

#[test]
fn selected_round_replay_rejects_a_noncanonical_or_duplicate_ten_player_roster_before_io() {
    let mut request = request();
    request.roster[9].steam_id = request.roster[0].steam_id.clone();

    let error = extract_round_replay(
        PathBuf::from("missing.dem"),
        &request,
        &ParseCancellation::default(),
    )
    .expect_err("a duplicate roster identity must fail closed");

    assert!(matches!(error, DemoError::Parse(message) if message.contains("roster")));
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR with the 2026 Major final demos"]
fn real_major_m1_round_20_materializes_every_requested_tick_with_exact_ten_player_state() {
    let root = std::env::var_os("VIBE_CS_REAL_DEMO_DIR")
        .map(PathBuf::from)
        .expect("VIBE_CS_REAL_DEMO_DIR");
    let mut request = request();
    request.input_sha256 =
        "04f26f0f092f24fd13e7939dc56e72a3783a61872500b97b09810ed5a2363697".to_owned();
    request.input_size = 438_520_684;
    request.round = 20;
    request.start_tick = 156_234;
    request.end_tick = 161_310;
    request.verified_total_ticks = 189_316;
    request.event_ticks.clear();
    request.roster = [
        ("76561197960690195", "FalleN", "A", "CT"),
        ("76561198058500492", "KSCERATO", "A", "CT"),
        ("76561198134401925", "YEKINDAR", "A", "CT"),
        ("76561198164970560", "yuurih", "A", "CT"),
        ("76561198200982290", "molodoy", "A", "CT"),
        ("76561197989430253", "karrigan", "B", "T"),
        ("76561197996678278", "TeSeS", "B", "T"),
        ("76561198041683378", "NiKo", "B", "T"),
        ("76561198074762801", "m0NESY", "B", "T"),
        ("76561199032006224", "kyousuke", "B", "T"),
    ]
    .into_iter()
    .map(|(steam_id, name, team, side)| RoundReplayRosterPlayer {
        steam_id: steam_id.to_owned(),
        name: name.to_owned(),
        team: team.to_owned(),
        side: side.to_owned(),
    })
    .collect();

    let artifact = extract_round_replay(
        root.join("furia-vs-falcons-m1-mirage.dem"),
        &request,
        &ParseCancellation::default(),
    )
    .expect("selected-round replay");

    assert_eq!(artifact.metadata.requested_tick_count, 636);
    assert_eq!(artifact.metadata.accepted_tick_count, 636);
    assert!(artifact.metadata.freeze_end_tick.is_some());
    assert!(
        artifact
            .frames
            .iter()
            .any(|frame| frame.players.iter().any(|player| player.pitch.abs() > 1.0))
    );
    assert!(
        artifact
            .frames
            .iter()
            .any(|frame| !frame.projectiles.is_empty())
    );
    assert_eq!(artifact.frames.len(), 636);
    assert_ne!(
        artifact.dynamic_props,
        [] as [vibe_cs_domain::ReplayDynamicProp; 0]
    );
    assert!(vibe_cs_domain::valid_replay_dynamic_props(
        &artifact.dynamic_props,
        artifact.frames.first().unwrap().tick,
        artifact.frames.last().unwrap().tick,
    ));
    assert_eq!(artifact.bullet_traces.len(), 13);
    assert_eq!(artifact.bullet_traces.first().unwrap().tick, 160_757);
    assert_eq!(artifact.bullet_traces.last().unwrap().tick, 161_310);
    let fires = artifact
        .frames
        .iter()
        .flat_map(|frame| &frame.weapon_fires)
        .collect::<Vec<_>>();
    assert_eq!(fires.len(), 83);
    assert!(fires.iter().any(|fire| fire.tick == 157_608
        && fire.player_id == "76561198134401925"
        && fire.weapon_item == 61
        && fire.silenced
        && fire.weapon_entity.is_some()));
    let players = || artifact.frames.iter().flat_map(|frame| &frame.players);
    assert!(players().any(|player| player.motion.scoped && player.motion.zoom_level > 0));
    assert!(players().any(|player| player.motion.active_weapon_ammo.is_some()));
    assert!(players().any(|player| player.motion.aim_punch_pitch != 0.0));
    assert_eq!(
        (
            artifact.hurt_events.len(),
            artifact.death_events.len(),
            artifact.grenade_throw_events.len()
        ),
        (14, 5, 14)
    );
    assert!(
        artifact
            .death_events
            .iter()
            .any(|event| event.hitgroup.is_some())
    );
    assert!(
        artifact
            .grenade_throw_events
            .iter()
            .any(|event| event.strength.is_some())
    );
    eprintln!(
        "Cologne Mirage R20: {} frames, {} shot records, {} finite traces, {} hurts, {} deaths, {} throws",
        artifact.frames.len(),
        fires.len(),
        artifact.bullet_traces.len(),
        artifact.hurt_events.len(),
        artifact.death_events.len(),
        artifact.grenade_throw_events.len()
    );
    assert!(
        artifact
            .frames
            .iter()
            .any(|frame| frame.weapon_fires.iter().any(|fire| fire.tick < frame.tick))
    );
    assert!(
        artifact
            .frames
            .iter()
            .flat_map(|frame| &frame.players)
            .any(|player| player.motion.reloading == Some(true))
    );
    assert!(
        artifact
            .frames
            .iter()
            .all(|frame| frame.players.len() == 10)
    );
    assert!(
        artifact
            .frames
            .iter()
            .all(|frame| frame.players.iter().all(|player| {
                player.money <= 100_000
                    && player.current_equipment_value <= 100_000
                    && player.round_start_equipment_value <= 100_000
            }))
    );
    assert_eq!(artifact.frames.first().unwrap().tick, 156_234);
    assert_eq!(artifact.frames.last().unwrap().tick, 161_310);
}
