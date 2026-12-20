use std::collections::HashSet;
use vibe_cs_domain::{DomainError, ReplayArtifact, ReplayFidelityMetadata, ReplayFrame};

const MAXIMUM_REPLAY_FRAMES: usize = vibe_cs_domain::REPLAY_MAX_FRAMES;
pub(super) const MAXIMUM_PLAYERS_PER_FRAME: usize = 64;
pub(super) const MAXIMUM_EFFECTS_PER_FRAME: usize = 512;
pub(super) const MAXIMUM_PLAYER_RECORDS: usize = vibe_cs_domain::REPLAY_MAX_PLAYER_RECORDS;
pub(super) const MAXIMUM_EFFECT_RECORDS: usize = vibe_cs_domain::REPLAY_MAX_EFFECT_RECORDS;
const MAXIMUM_TEXT_BYTES: usize = 512;

pub(super) fn validate_generated_artifact(artifact: &ReplayArtifact) -> Result<(), DomainError> {
    if vibe_cs_domain::valid_he_detonations(
        &artifact.he_detonations,
        artifact.fidelity.start_tick,
        artifact.fidelity.end_tick,
        artifact.fidelity.tick_rate,
    ) && vibe_cs_domain::valid_bullet_traces(
        &artifact.bullet_traces,
        artifact.fidelity.start_tick,
        artifact.fidelity.end_tick,
        artifact.fidelity.tick_rate,
    ) && frames_are_valid(&artifact.frames)
        && fidelity_is_valid(&artifact.fidelity, &artifact.frames)
        && combat_events_are_valid(
            &artifact.frames,
            &artifact.fidelity,
            &artifact.hurt_events,
            &artifact.death_events,
            &artifact.grenade_throw_events,
        )
    {
        Ok(())
    } else {
        Err(DomainError::InvalidInput(
            "generated replay exceeds cache limits or contains invalid fidelity/coordinates"
                .to_owned(),
        ))
    }
}

pub(super) fn combat_events_are_valid(
    frames: &[ReplayFrame],
    fidelity: &ReplayFidelityMetadata,
    hurt: &[vibe_cs_domain::ReplayHurtEvent],
    death: &[vibe_cs_domain::ReplayDeathEvent],
    throws: &[vibe_cs_domain::ReplayGrenadeThrowEvent],
) -> bool {
    if hurt.is_empty() && death.is_empty() && throws.is_empty() {
        return true;
    }
    let roster = frames
        .iter()
        .flat_map(|frame| &frame.players)
        .map(|player| player.id.as_str())
        .collect::<HashSet<_>>();
    vibe_cs_domain::valid_replay_combat_events(
        hurt,
        death,
        throws,
        [fidelity.start_tick, fidelity.end_tick],
        |id| roster.contains(id),
    )
}

pub(super) fn fidelity_is_valid(fidelity: &ReplayFidelityMetadata, frames: &[ReplayFrame]) -> bool {
    if !vibe_cs_domain::valid_replay_dynamic_props(
        fidelity.dynamic_props.as_deref().unwrap_or_default(),
        fidelity.start_tick,
        fidelity.end_tick,
    ) {
        return false;
    }
    let Some(first) = frames.first() else {
        return false;
    };
    let Some(last) = frames.last() else {
        return false;
    };
    fidelity.tick_rate.is_finite()
        && (8.0..=1024.0).contains(&fidelity.tick_rate)
        && fidelity.frame_count == u64::try_from(frames.len()).unwrap_or(u64::MAX)
        && fidelity.positioned_event_count
            <= u64::try_from(MAXIMUM_EFFECT_RECORDS).unwrap_or(u64::MAX)
        && fidelity.start_tick == first.tick
        && fidelity.end_tick == last.tick
}

pub(super) fn frames_are_valid(frames: &[ReplayFrame]) -> bool {
    if frames.is_empty() || frames.len() > MAXIMUM_REPLAY_FRAMES {
        return false;
    }
    let mut previous_tick = None;
    let mut player_records = 0_usize;
    let mut effect_records = 0_usize;
    for frame in frames {
        if previous_tick.is_some_and(|tick| frame.tick <= tick)
            || frame.players.len() > MAXIMUM_PLAYERS_PER_FRAME
            || frame.projectiles.len() > MAXIMUM_EFFECTS_PER_FRAME
        {
            return false;
        }
        let Some(next_player_records) = player_records.checked_add(frame.players.len()) else {
            return false;
        };
        if next_player_records > MAXIMUM_PLAYER_RECORDS {
            return false;
        }
        player_records = next_player_records;
        let Some(next_effect_records) = effect_records.checked_add(frame.projectiles.len()) else {
            return false;
        };
        if next_effect_records > MAXIMUM_EFFECT_RECORDS {
            return false;
        }
        effect_records = next_effect_records;
        previous_tick = Some(frame.tick);
        if frame.players.iter().any(|player| {
            !valid_coordinates(player.position)
                || !matches!(player.team.as_str(), "A" | "B")
                || player.id.len() > MAXIMUM_TEXT_BYTES
                || player.name.len() > MAXIMUM_TEXT_BYTES
                || player.team.len() > MAXIMUM_TEXT_BYTES
                || player.weapon.len() > MAXIMUM_TEXT_BYTES
                || !player.yaw.is_finite()
                || !player.pitch.is_finite()
                || !(0.0..=1.0).contains(&player.duck)
                || player.pose.as_ref().is_some_and(|pose| !pose.valid())
                || player.view.as_deref().is_some_and(|view| !view.valid())
                || player
                    .motion
                    .is_some_and(|motion| !motion.valid_at_tick(frame.tick))
                || player
                    .weapon_paint
                    .is_some_and(|paint| paint.kit == 0 || !(0.0..=1.0).contains(&paint.wear))
        }) || frame.projectiles.iter().any(|effect| {
            !valid_coordinates(effect.position)
                || !effect.valid_angles()
                || effect.kind.len() > MAXIMUM_TEXT_BYTES
                || effect.id.len() > MAXIMUM_TEXT_BYTES
                || effect
                    .owner_id
                    .as_ref()
                    .is_some_and(|id| id.len() > MAXIMUM_TEXT_BYTES)
                || effect.start_tick > effect.end_tick
                || effect
                    .radius
                    .is_some_and(|radius| !radius.is_finite() || !(0.0..=4096.0).contains(&radius))
                || effect.flames.len() > vibe_cs_domain::REPLAY_MAX_FLAMES
                || (effect.smoke_color.is_some()
                    && (effect.kind != "smoke"
                        || effect.phase != vibe_cs_domain::ReplayProjectilePhase::Effect))
                || !effect.flames.iter().copied().all(valid_coordinates)
        }) || frame.bomb.as_ref().is_some_and(|bomb| {
            !valid_coordinates(bomb.position)
                || bomb.state.len() > MAXIMUM_TEXT_BYTES
                || bomb
                    .carrier_id
                    .as_ref()
                    .is_some_and(|carrier| carrier.len() > MAXIMUM_TEXT_BYTES)
        }) {
            return false;
        }
    }
    true
}

fn valid_coordinates(position: [f64; 3]) -> bool {
    position.iter().all(|coordinate| coordinate.is_finite())
}
