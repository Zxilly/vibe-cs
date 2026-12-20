use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use tempfile::TempDir;
use uuid::Uuid;
use vibe_cs_domain::{
    RoundReplayFieldAvailability, RoundReplayFields, RoundReplayFrame, RoundReplayMetadata,
    RoundReplayPlayer, RoundReplayRosterPlayer,
};

use super::*;

fn request() -> RoundReplayRequest {
    RoundReplayRequest {
        producer_run_id: Uuid::new_v4(),
        demo_id: Uuid::new_v4(),
        input_sha256: "a".repeat(64),
        input_size: 100,
        round: 1,
        start_tick: 100,
        end_tick: 116,
        verified_total_ticks: 1_000,
        tick_rate: 64.0,
        event_ticks: Vec::new(),
        roster: (0..10)
            .map(|index| RoundReplayRosterPlayer {
                steam_id: format!("7656119{:010}", index + 1),
                name: format!("P{}", index + 1),
                team: if index < 5 { "A" } else { "B" }.to_owned(),
                side: if index < 5 { "T" } else { "CT" }.to_owned(),
            })
            .collect(),
    }
}

fn artifact(request: &RoundReplayRequest) -> RoundReplayArtifact {
    let players = request
        .roster
        .iter()
        .map(|player| RoundReplayPlayer {
            pitch: 0.0,
            steam_id: player.steam_id.clone(),
            name: player.name.clone(),
            team: player.team.clone(),
            side: player.side.clone(),
            position: [0.0, 0.0, 0.0],
            yaw: 0.0,
            health: 100,
            armor: 100,
            life_state: 0,
            alive: true,
            money: 800,
            current_equipment_value: 200,
            round_start_equipment_value: 200,
            has_helmet: false,
            active_weapon_name: None,
            motion: vibe_cs_domain::ReplayMotion::default(),
        })
        .collect::<Vec<_>>();
    RoundReplayArtifact {
        dynamic_props: Vec::new(),
        he_detonations: Vec::new(),
        bullet_traces: Vec::new(),
        hurt_events: Vec::new(),
        death_events: Vec::new(),
        grenade_throw_events: Vec::new(),
        metadata: RoundReplayMetadata {
            producer_run_id: request.producer_run_id,
            demo_id: request.demo_id,
            input_sha256: request.input_sha256.clone(),
            input_size: request.input_size,
            round: request.round,
            start_tick: request.start_tick,
            end_tick: request.end_tick,
            tick_rate: request.tick_rate,
            sampling_contract_version: vibe_cs_demo::ROUND_REPLAY_SAMPLING_CONTRACT_VERSION,
            sample_interval_ticks: vibe_cs_demo::ROUND_REPLAY_SAMPLE_INTERVAL_TICKS,
            requested_tick_count: 2,
            accepted_tick_count: 2,
            event_tick_count: 0,
            freeze_end_tick: Some(100),
            players_per_frame: 10,
            fields: RoundReplayFields {
                pitch: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                position: RoundReplayFieldAvailability::Required,
                yaw: RoundReplayFieldAvailability::Required,
                health: RoundReplayFieldAvailability::Required,
                armor: RoundReplayFieldAvailability::Required,
                life_state: RoundReplayFieldAvailability::Required,
                money: RoundReplayFieldAvailability::Required,
                current_equipment_value: RoundReplayFieldAvailability::Required,
                round_start_equipment_value: RoundReplayFieldAvailability::Required,
                has_helmet: RoundReplayFieldAvailability::Required,
                active_weapon_name: RoundReplayFieldAvailability::Nullable,
            },
        },
        frames: vec![
            RoundReplayFrame {
                projectiles: Vec::new(),
                weapon_fires: Vec::new(),
                bomb: None,
                tick: request.start_tick,
                players: players.clone(),
            },
            RoundReplayFrame {
                projectiles: Vec::new(),
                weapon_fires: Vec::new(),
                bomb: None,
                tick: request.end_tick,
                players,
            },
        ],
    }
}

#[test]
fn selected_round_messagepack_shares_smoke_history_across_frames() {
    use vibe_cs_domain::{ReplayProjectile, ReplayProjectilePhase, ReplaySmokeKeyframe};

    let mut round = artifact(&request());
    let start_tick = round.frames[0].tick;
    let effect = ReplayProjectile {
        id: "smoke:1".into(),
        kind: "smoke".into(),
        phase: ReplayProjectilePhase::Effect,
        start_tick,
        end_tick: round.metadata.end_tick,
        position: [0.0; 3],
        angles: None,
        owner_id: None,
        active: true,
        radius: None,
        masks_vision: true,
        flames: vec![],
        smoke_color: None,
        smoke_field: Some(
            [ReplaySmokeKeyframe {
                tick: start_tick,
                server_tick: 1234,
                cells: vec![1, 128, 2, 0, 123, 255],
            }]
            .into(),
        ),
    };
    for frame in &mut round.frames {
        frame.projectiles.push(effect.clone());
    }
    let mut bytes = Vec::new();
    vibe_cs_demo::worker_protocol::write_message(&mut bytes, MAXIMUM_ENTRY_BYTES, &round).unwrap();
    let decoded: RoundReplayArtifact =
        vibe_cs_demo::worker_protocol::read_message(bytes.as_slice(), MAXIMUM_ENTRY_BYTES).unwrap();
    let first = decoded.frames[0].projectiles[0]
        .smoke_field
        .as_ref()
        .unwrap();
    let second = decoded.frames[1].projectiles[0]
        .smoke_field
        .as_ref()
        .unwrap();
    assert_eq!(round, decoded);
    assert!(Arc::ptr_eq(first, second));
}

#[tokio::test]
async fn exact_round_cache_reuses_one_generation_and_repairs_corruption() {
    let temporary = TempDir::new().unwrap();
    let cache = RoundReplayCache::new(temporary.path().join("rounds"));
    let request = request();
    let calls = Arc::new(AtomicUsize::new(0));
    let first_calls = Arc::clone(&calls);
    let expected = artifact(&request);
    let first = cache
        .resolve(&request, || async move {
            first_calls.fetch_add(1, Ordering::SeqCst);
            Ok(expected)
        })
        .await
        .unwrap();
    let second_calls = Arc::clone(&calls);
    let second = cache
        .resolve(&request, || async move {
            second_calls.fetch_add(1, Ordering::SeqCst);
            panic!("cache hit must not regenerate")
        })
        .await
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let key = cache_key(&request).unwrap();
    tokio::fs::write(
        temporary
            .path()
            .join("rounds")
            .join(format!("{key}.round.mpk")),
        b"invalid cache record",
    )
    .await
    .unwrap();
    let repaired_calls = Arc::clone(&calls);
    let repaired_artifact = artifact(&request);
    let repaired = cache
        .resolve(&request, || async move {
            repaired_calls.fetch_add(1, Ordering::SeqCst);
            Ok(repaired_artifact)
        })
        .await
        .unwrap();
    assert_eq!(repaired, first);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
