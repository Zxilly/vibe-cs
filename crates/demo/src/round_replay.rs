use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::Path,
};

use source2_demo::prelude::Parser as MetadataParser;
use vibe_cs_domain::{
    RoundReplayArtifact, RoundReplayFieldAvailability, RoundReplayFields, RoundReplayFrame,
    RoundReplayMetadata, RoundReplayPlayer, RoundReplayRequest,
};

use crate::{
    DemoError, DemoResult, ParseCancellation, ValidationLimits, engine::verified_replay_metadata,
    validation::read_validated_demo,
};

pub const ROUND_REPLAY_SAMPLING_CONTRACT_VERSION: u32 = 18;
pub const ROUND_REPLAY_SAMPLE_INTERVAL_TICKS: u32 = 8;
pub const MAXIMUM_ROUND_REPLAY_FRAMES: usize = 2_048;

/// Extracts exact selected-tick player state for one producer-bound round.
///
/// # Errors
///
/// Returns an error when the request is not a bounded exact round or when the
/// source/parser cannot prove the complete ten-player state.
pub fn extract_round_replay(
    path: impl AsRef<Path>,
    request: &RoundReplayRequest,
    cancellation: &ParseCancellation,
) -> DemoResult<RoundReplayArtifact> {
    let roster = validate_request(request)?;
    let requested_ticks = requested_ticks(request)?;
    let (validated, bytes) = read_validated_demo(path, ValidationLimits::default(), cancellation)?;
    if validated.sha256 != request.input_sha256 || validated.size != request.input_size {
        return Err(DemoError::Unavailable {
            capability: "selected-round replay",
            reason: "the current Demo source does not match the producer run fingerprint"
                .to_owned(),
        });
    }
    cancellation.check()?;

    let metadata = MetadataParser::new(&bytes)
        .map_err(|error| DemoError::Parse(format!("metadata parser: {error}")))?;
    let (total_ticks, _, tick_rate) = verified_replay_metadata(metadata.replay_info())?;
    if u64::from(total_ticks) != request.verified_total_ticks
        || (tick_rate - request.tick_rate).abs() > f64::EPSILON
    {
        return Err(DemoError::Unavailable {
            capability: "selected-round replay",
            reason: "the producer run replay header does not match the current Demo source"
                .to_owned(),
        });
    }

    let requested_tick_count = requested_ticks.len();
    let requested_ticks = crate::replay_snapshots::select_snapshot_ticks(&bytes, &requested_ticks)?;
    let mut utility =
        crate::replay_projectiles::read_utility_events(&bytes, tick_rate, cancellation)?;
    let freeze_ticks = utility
        .freeze_ends
        .into_iter()
        .filter(|tick| (request.start_tick..=request.end_tick).contains(tick))
        .collect::<BTreeSet<_>>();
    if freeze_ticks.len() > 1 {
        return Err(DemoError::Parse(
            "selected-round replay contains ambiguous freeze-end events".to_owned(),
        ));
    }
    let freeze_end_tick = freeze_ticks.into_iter().next();
    utility.events.push(crate::replay::round_boundary(
        request.start_tick,
        tick_rate,
    )?);
    let crate::replay_snapshots::ReplaySnapshots {
        players,
        fires,
        traces: bullet_traces,
        combat,
        dynamic_props,
    } = crate::replay_snapshots::read_player_snapshots(
        &bytes,
        &requested_ticks,
        &[],
        cancellation,
        MAXIMUM_ROUND_REPLAY_FRAMES * 64,
        tick_rate,
    )?;
    let mut frames = materialize_frames(players, request, &roster, &requested_ticks)?;
    crate::replay_weapon_fire::bucket(
        fires,
        &[[request.start_tick, request.end_tick]],
        &roster,
        &requested_ticks,
        |index, fire| {
            frames[index].weapon_fires.push(fire);
        },
    )?;
    let mut evidence = crate::replay_projectiles::read_projectiles(
        &bytes,
        &requested_ticks,
        &utility.events,
        cancellation,
    )?;
    let mut utility_frames = requested_ticks
        .iter()
        .map(|tick| vibe_cs_domain::ReplayFrame {
            weapon_fires: Vec::new(),
            tick: *tick,
            players: Vec::new(),
            projectiles: evidence.flights.remove(tick).unwrap_or_default(),
            bomb: None,
        })
        .collect::<Vec<_>>();
    crate::replay::apply_replay_state(
        &mut utility_frames,
        &utility.events,
        &evidence.flames,
        &evidence.smoke,
    )?;
    for (frame, utility) in frames.iter_mut().zip(utility_frames) {
        frame.projectiles = utility.projectiles;
        frame.bomb = utility.bomb;
    }
    let tick_count = u32::try_from(requested_ticks.len())
        .map_err(|_| DemoError::MetadataUnavailable("selected-round replay tick count overflow"))?;
    Ok(RoundReplayArtifact {
        dynamic_props,
        bullet_traces,
        hurt_events: combat.hurt,
        death_events: combat.death,
        grenade_throw_events: combat.throws,
        he_detonations: crate::replay::he_detonations(
            &utility.events,
            frames.first().map_or(0, |f| f.tick),
            frames.last().map_or(0, |f| f.tick),
            tick_rate,
        )?,
        metadata: RoundReplayMetadata {
            producer_run_id: request.producer_run_id,
            demo_id: request.demo_id,
            input_sha256: request.input_sha256.clone(),
            input_size: request.input_size,
            round: request.round,
            start_tick: request.start_tick,
            end_tick: request.end_tick,
            tick_rate: request.tick_rate,
            sampling_contract_version: ROUND_REPLAY_SAMPLING_CONTRACT_VERSION,
            sample_interval_ticks: ROUND_REPLAY_SAMPLE_INTERVAL_TICKS,
            requested_tick_count: u32::try_from(requested_tick_count)
                .map_err(|_| DemoError::MetadataUnavailable("round requested tick count"))?,
            accepted_tick_count: tick_count,
            event_tick_count: u32::try_from(
                request
                    .event_ticks
                    .iter()
                    .copied()
                    .collect::<HashSet<_>>()
                    .len(),
            )
            .map_err(|_| {
                DemoError::MetadataUnavailable("selected-round replay event tick count overflow")
            })?,
            freeze_end_tick,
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
        frames,
    })
}

fn materialize_frames(
    snapshots: Vec<crate::replay_snapshots::PlayerSnapshot>,
    request: &RoundReplayRequest,
    roster_ids: &[u64],
    requested_ticks: &[u64],
) -> DemoResult<Vec<RoundReplayFrame>> {
    let roster = roster_ids
        .iter()
        .copied()
        .zip(&request.roster)
        .collect::<HashMap<_, _>>();
    let mut by_tick = requested_ticks
        .iter()
        .copied()
        .map(|tick| (tick, Vec::with_capacity(10)))
        .collect::<HashMap<_, _>>();
    for snapshot in snapshots {
        let Some(player) = roster.get(&snapshot.steam_id) else {
            return Err(DemoError::Parse(
                "selected-round replay contains an extra competitive player".to_owned(),
            ));
        };
        if snapshot.side.as_str() != player.side {
            return Err(DemoError::Parse(format!(
                "selected-round replay side conflicts for {} at tick {}",
                player.steam_id, snapshot.tick
            )));
        }
        by_tick
            .get_mut(&snapshot.tick)
            .expect("requested snapshot tick")
            .push(RoundReplayPlayer {
                steam_id: player.steam_id.clone(),
                name: player.name.clone(),
                team: player.team.clone(),
                side: player.side.clone(),
                position: snapshot.position,
                yaw: snapshot.yaw,
                pitch: snapshot.pitch,
                health: snapshot.health,
                armor: snapshot.armor,
                life_state: snapshot.life_state,
                alive: snapshot.life_state == 0 && snapshot.health > 0,
                money: snapshot.money,
                current_equipment_value: snapshot.current_equipment_value,
                round_start_equipment_value: snapshot.round_start_equipment_value,
                has_helmet: snapshot.has_helmet,
                active_weapon_name: snapshot.active_weapon_name,
                motion: snapshot.motion,
            });
    }
    requested_ticks
        .iter()
        .map(|tick| {
            let mut players = by_tick.remove(tick).expect("requested tick");
            players.sort_by(|left, right| left.steam_id.cmp(&right.steam_id));
            if players.len() != 10 {
                return Err(DemoError::Unavailable {
                    capability: "selected-round replay",
                    reason: format!(
                        "tick {tick} does not contain the exact verified ten-player roster"
                    ),
                });
            }
            Ok(RoundReplayFrame {
                weapon_fires: Vec::new(),
                tick: *tick,
                players,
                projectiles: Vec::new(),
                bomb: None,
            })
        })
        .collect()
}

fn validate_request(request: &RoundReplayRequest) -> DemoResult<Vec<u64>> {
    if request.producer_run_id.is_nil()
        || request.demo_id.is_nil()
        || request.input_size == 0
        || !is_sha256(&request.input_sha256)
        || !request.tick_rate.is_finite()
        || !(8.0..=1_024.0).contains(&request.tick_rate)
        || request.round == 0
        || request.start_tick > request.end_tick
        || request.end_tick > request.verified_total_ticks
    {
        return Err(DemoError::Parse(
            "selected-round replay has invalid round bounds".to_owned(),
        ));
    }
    if request
        .event_ticks
        .iter()
        .any(|tick| !(request.start_tick..=request.end_tick).contains(tick))
    {
        return Err(DemoError::Parse(
            "selected-round replay event tick is outside the exact round".to_owned(),
        ));
    }
    validate_roster(request)
}

fn validate_roster(request: &RoundReplayRequest) -> DemoResult<Vec<u64>> {
    if request.roster.len() != 10 {
        return Err(DemoError::Parse(
            "selected-round replay roster must contain exactly ten players".to_owned(),
        ));
    }
    let mut identities = HashSet::with_capacity(request.roster.len());
    let mut team_counts = HashMap::<&str, usize>::new();
    let mut side_counts = HashMap::<&str, usize>::new();
    let mut team_sides = HashMap::<&str, &str>::new();
    let mut roster = Vec::with_capacity(request.roster.len());
    for player in &request.roster {
        let Some(steam_id) = parse_steam_id(&player.steam_id) else {
            return Err(DemoError::Parse(
                "selected-round replay roster contains a noncanonical player".to_owned(),
            ));
        };
        if !identities.insert(steam_id)
            || !is_bounded_text(&player.name, 128)
            || !matches!(player.team.as_str(), "A" | "B")
            || !matches!(player.side.as_str(), "T" | "CT")
        {
            return Err(DemoError::Parse(
                "selected-round replay roster contains a noncanonical player".to_owned(),
            ));
        }
        roster.push(steam_id);
        *team_counts.entry(&player.team).or_default() += 1;
        *side_counts.entry(&player.side).or_default() += 1;
        if team_sides
            .insert(&player.team, &player.side)
            .is_some_and(|side| side != player.side)
        {
            return Err(DemoError::Parse(
                "selected-round replay roster maps one team to conflicting sides".to_owned(),
            ));
        }
    }
    if team_counts.get("A") != Some(&5)
        || team_counts.get("B") != Some(&5)
        || side_counts.get("T") != Some(&5)
        || side_counts.get("CT") != Some(&5)
        || team_sides.get("A") == team_sides.get("B")
    {
        return Err(DemoError::Parse(
            "selected-round replay roster is not one verified 5v5 Team A/B mapping".to_owned(),
        ));
    }
    Ok(roster)
}

fn requested_ticks(request: &RoundReplayRequest) -> DemoResult<Vec<u64>> {
    let mut ticks = BTreeSet::new();
    let mut tick = request.start_tick;
    loop {
        ticks.insert(tick);
        if tick >= request.end_tick {
            break;
        }
        tick = tick
            .checked_add(u64::from(ROUND_REPLAY_SAMPLE_INTERVAL_TICKS))
            .unwrap_or(request.end_tick)
            .min(request.end_tick);
    }
    ticks.insert(request.end_tick);
    ticks.extend(request.event_ticks.iter().copied());
    if ticks.len() > MAXIMUM_ROUND_REPLAY_FRAMES {
        return Err(DemoError::ParserResourceLimit {
            resource: "selected_round_replay_frames".to_owned(),
            limit: MAXIMUM_ROUND_REPLAY_FRAMES,
            actual: ticks.len(),
        });
    }
    Ok(ticks.into_iter().collect())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value.bytes().all(|byte| !byte.is_ascii_uppercase())
}

fn parse_steam_id(value: &str) -> Option<u64> {
    if value.len() != 17 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let steam_id = value.parse::<u64>().ok()?;
    let universe = (steam_id >> 56) & 0xff;
    let account_type = (steam_id >> 52) & 0x0f;
    let instance = (steam_id >> 32) & 0x000f_ffff;
    let account_id = steam_id & u64::from(u32::MAX);
    (universe == 1 && account_type == 1 && instance == 1 && account_id != 0).then_some(steam_id)
}

fn is_bounded_text(value: &str, maximum_chars: usize) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.chars().count() <= maximum_chars
        && !value.contains(['\r', '\n', '\0'])
}

#[cfg(test)]
mod tests;
