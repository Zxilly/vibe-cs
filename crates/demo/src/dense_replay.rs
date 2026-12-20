use std::{collections::HashMap, path::Path};

use source2_demo::prelude::Parser as MetadataParser;
use vibe_cs_domain::{
    REPLAY_MAX_FRAMES, REPLAY_MAX_PLAYER_RECORDS, ReplayArtifact, ReplayFidelityMetadata,
    ReplayFidelityMode, ReplayFrame, ReplayPlayer, ReplayRequest,
};

use crate::{
    DemoError, DemoResult, ParseCancellation, ValidationLimits,
    engine::verified_replay_metadata,
    replay::apply_replay_state,
    replay_projectiles::read_projectiles,
    replay_snapshots::{read_player_snapshots, select_dense_ticks},
    validation::read_validated_demo,
};

/// Extract a complete selected-tick replay directly from the immutable Demo.
/// Statistics events contribute utility lifetimes and bomb state, never substitute
/// stale event positions for player snapshots.
///
/// # Errors
/// Rejects changed input, invalid selection bounds, missing player state and
/// parser resource limits. It never returns a synthetic or event-only replay.
#[allow(
    clippy::missing_panics_doc,
    reason = "snapshot tick membership is established by the bounded snapshot reader"
)]
pub fn extract_replay(
    path: impl AsRef<Path>,
    request: &ReplayRequest,
    cancellation: &ParseCancellation,
) -> DemoResult<ReplayArtifact> {
    let fingerprint = &request.input;
    let mut identities = HashMap::new();
    for player in &request.roster {
        let id = player
            .id
            .parse::<u64>()
            .ok()
            .filter(|id| *id != 0)
            .ok_or_else(|| {
                DemoError::Parse("replay requires canonical Steam identities".to_owned())
            })?;
        if !matches!(player.team.as_str(), "A" | "B") || identities.insert(id, player).is_some() {
            return Err(DemoError::Parse(
                "replay requires unique stable Team A/B identities".to_owned(),
            ));
        }
    }
    if identities.is_empty() || identities.len() > 64 {
        return Err(DemoError::ParserResourceLimit {
            resource: "replay_roster".to_owned(),
            limit: 64,
            actual: identities.len(),
        });
    }
    let (validated, bytes) = read_validated_demo(path, ValidationLimits::default(), cancellation)?;
    if validated.size != fingerprint.size
        || !validated.sha256.eq_ignore_ascii_case(&fingerprint.sha256)
    {
        return Err(DemoError::Unavailable {
            capability: "replay",
            reason: "the Demo no longer matches its analyzed source fingerprint".to_owned(),
        });
    }
    let metadata =
        MetadataParser::new(&bytes).map_err(|error| DemoError::Parse(error.to_string()))?;
    let (total_ticks, _, tick_rate) = verified_replay_metadata(metadata.replay_info())?;
    if request.verified_total_ticks != total_ticks
        || (request.tick_rate - tick_rate).abs() > f64::EPSILON
    {
        return Err(DemoError::Unavailable {
            capability: "replay",
            reason: "replay header differs from the analyzed source".to_owned(),
        });
    }
    let players = identities.keys().copied().collect::<Vec<_>>();
    let maximum_frames = REPLAY_MAX_FRAMES.min(REPLAY_MAX_PLAYER_RECORDS / players.len());
    let mut events = request.utility_events.clone();
    for [start, _] in &request.rounds {
        events.push(crate::replay::round_boundary(*start, tick_rate)?);
    }
    let mut selection = select_dense_ticks(&bytes, request, maximum_frames, cancellation)?;
    let mut evidence = loop {
        let cadence = selection.samples.len();
        selection.include_bounces(maximum_frames)?;
        match read_projectiles(&bytes, &selection.samples, &events, cancellation) {
            // The decoder charges individual inferno flames, while ARPL
            // groups them under one effect. Retry with fewer packet samples.
            Err(DemoError::ParserResourceLimit { ref resource, .. })
                if resource == "collected player rows" && cadence > 1 =>
            {
                selection.set_maximum(&bytes, cadence * 3 / 4, cancellation)?;
            }
            result => break result?,
        }
    };
    let ticks = &selection.samples;
    let sample = read_player_snapshots(
        &bytes,
        ticks,
        &players,
        cancellation,
        REPLAY_MAX_PLAYER_RECORDS,
        tick_rate,
    )?;
    let mut snapshots = sample.players.into_iter().peekable();
    let mut frames = Vec::with_capacity(ticks.len());
    for &tick in ticks {
        let mut players = Vec::with_capacity(identities.len());
        while let Some(snapshot) = snapshots.next_if(|snapshot| snapshot.tick == tick) {
            let player = identities[&snapshot.steam_id];
            players.push(ReplayPlayer {
                id: player.id.clone(),
                name: player.name.clone(),
                team: player.team.clone(),
                position: snapshot.position,
                yaw: snapshot.yaw,
                pitch: snapshot.pitch,
                health: snapshot.health,
                armor: snapshot.armor,
                alive: snapshot.life_state == 0 && snapshot.health > 0,
                weapon: snapshot.active_weapon_name.unwrap_or_default(),
                input: snapshot.input,
                side: Some(snapshot.side),
                character: snapshot.character,
                duck: snapshot.duck,
                weapon_item: snapshot.weapon_item,
                weapon_paint: snapshot.weapon_paint,
                pose: snapshot.pose,
                view: snapshot.view,
                motion: Some(snapshot.motion),
                inventory: snapshot.inventory,
            });
        }
        if players.is_empty() {
            return Err(DemoError::Unavailable {
                capability: "replay",
                reason: format!("no competitive player snapshots were captured at tick {tick}"),
            });
        }
        frames.push(ReplayFrame {
            weapon_fires: Vec::new(),
            tick,
            players,
            projectiles: Vec::new(),
            bomb: None,
        });
    }
    crate::replay_weapon_fire::bucket(
        sample.fires,
        &request.rounds,
        &players,
        ticks,
        |index, fire| {
            frames[index].weapon_fires.push(fire);
        },
    )?;
    for frame in &mut frames {
        frame.projectiles = evidence.flights.remove(&frame.tick).unwrap_or_default();
    }
    apply_replay_state(&mut frames, &events, &evidence.flames, &evidence.smoke)?;
    cancellation.check()?;
    let mut replay = ReplayArtifact {
        bullet_traces: sample.traces,
        hurt_events: sample.combat.hurt,
        death_events: sample.combat.death,
        grenade_throw_events: sample.combat.throws,
        he_detonations: crate::replay::he_detonations(
            &events,
            frames.first().map_or(0, |f| f.tick),
            frames.last().map_or(0, |f| f.tick),
            tick_rate,
        )?,
        fidelity: ReplayFidelityMetadata {
            mode: ReplayFidelityMode::Hybrid,
            tick_rate,
            frame_count: frames.len() as u64,
            positioned_event_count: events
                .iter()
                .filter(|event| event.position.is_some())
                .count() as u64,
            start_tick: frames.first().map_or(0, |frame| frame.tick),
            end_tick: frames.last().map_or(0, |frame| frame.tick),
            dynamic_props: Some(sample.dynamic_props),
        },
        frames,
    };
    selection.fit_worker_response(&bytes, &mut replay, cancellation)?;
    Ok(replay)
}
