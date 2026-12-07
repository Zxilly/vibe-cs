use vibe_cs_domain::{DomainError, RoundReplayArtifact, RoundReplayRequest};

pub(super) fn validate_artifact(
    artifact: &RoundReplayArtifact,
    request: &RoundReplayRequest,
) -> Result<(), DomainError> {
    let metadata = &artifact.metadata;
    let start = artifact.frames.first().map_or(0, |frame| frame.tick);
    let end = artifact.frames.last().map_or(0, |frame| frame.tick);
    if !vibe_cs_domain::valid_replay_dynamic_props(&artifact.dynamic_props, start, end)
        || !vibe_cs_domain::valid_he_detonations(
            &artifact.he_detonations,
            start,
            end,
            metadata.tick_rate,
        )
        || !vibe_cs_domain::valid_bullet_traces(
            &artifact.bullet_traces,
            start,
            end,
            metadata.tick_rate,
        )
        || metadata.producer_run_id != request.producer_run_id
        || metadata.demo_id != request.demo_id
        || metadata.input_sha256 != request.input_sha256
        || metadata.input_size != request.input_size
        || metadata.round != request.round
        || metadata.start_tick != request.start_tick
        || metadata.end_tick != request.end_tick
        || metadata.sampling_contract_version
            != vibe_cs_demo::ROUND_REPLAY_SAMPLING_CONTRACT_VERSION
        || metadata.sample_interval_ticks != vibe_cs_demo::ROUND_REPLAY_SAMPLE_INTERVAL_TICKS
        || metadata.players_per_frame != 10
        || metadata
            .freeze_end_tick
            .is_some_and(|tick| !(request.start_tick..=request.end_tick).contains(&tick))
        || metadata.accepted_tick_count as usize != artifact.frames.len()
        || metadata.accepted_tick_count > metadata.requested_tick_count
        || artifact
            .frames
            .first()
            .is_none_or(|frame| frame.tick.abs_diff(request.start_tick) > 16)
        || artifact
            .frames
            .last()
            .is_none_or(|frame| frame.tick.abs_diff(request.end_tick) > 16)
        || artifact
            .frames
            .iter()
            .any(|frame| frame.players.len() != 10)
    {
        return Err(DomainError::InvalidInput(
            "round replay cache provenance mismatch".to_owned(),
        ));
    }
    let roster = request
        .roster
        .iter()
        .map(|player| (player.steam_id.as_str(), player))
        .collect::<std::collections::BTreeMap<_, _>>();
    if !vibe_cs_domain::valid_replay_combat_events(
        &artifact.hurt_events,
        &artifact.death_events,
        &artifact.grenade_throw_events,
        [start, end],
        |id| roster.contains_key(id),
    ) {
        return Err(DomainError::InvalidInput(
            "round replay cache combat event mismatch".to_owned(),
        ));
    }
    let mut previous_tick = None;
    for frame in &artifact.frames {
        if !(request.start_tick..=request.end_tick).contains(&frame.tick)
            || previous_tick.is_some_and(|previous| frame.tick <= previous)
        {
            return Err(DomainError::InvalidInput(
                "round replay cache tick order mismatch".to_owned(),
            ));
        }
        previous_tick = Some(frame.tick);
        let players = frame
            .players
            .iter()
            .map(|player| (player.steam_id.as_str(), player))
            .collect::<std::collections::BTreeMap<_, _>>();
        if players.len() != 10 || players.keys().ne(roster.keys()) {
            return Err(DomainError::InvalidInput(
                "round replay cache roster mismatch".to_owned(),
            ));
        }
        for (steam_id, player) in players {
            let expected = roster[steam_id];
            if player.name != expected.name
                || player.team != expected.team
                || player.side != expected.side
                || player
                    .position
                    .iter()
                    .any(|value| !value.is_finite() || value.abs() > 1_000_000.0)
                || !player.yaw.is_finite()
                || !player.pitch.is_finite()
                || player.yaw.abs() > 360.0
                || player.health > 200
                || player.armor > 200
                || player.life_state > 255
                || player.money > 100_000
                || player.current_equipment_value > 100_000
                || player.round_start_equipment_value > 100_000
                || player.alive != (player.life_state == 0 && player.health > 0)
                || !player.motion.valid_at_tick(frame.tick)
                || player.active_weapon_name.as_ref().is_some_and(|weapon| {
                    weapon.len() > 128 || weapon.chars().any(char::is_control)
                })
            {
                return Err(DomainError::InvalidInput(
                    "round replay cache player state mismatch".to_owned(),
                ));
            }
        }
    }
    Ok(())
}
