//! ARPL v18, the only whole-replay wire: shared identities/strings, a palette of
//! player looks (side, character, active weapon item and paint) and a bounded
//! zlib payload. Coordinates use 1/16-unit deltas; angles use 1/128 degree;
//! the crouch amount uses 1/255 steps. Inferno flames are deltas chained from
//! their effect position. The player pose begins with a u8
//! header whose low five bits are the sample count (a zero header alone means
//! absent), bit 5 velocity, bit 6 `AimCS` and bit 7 weapon layers. Then follow
//! the samples (clip string index plus UNORM16 phase and weight), the velocity
//! as three i16 in 1/16 unit/s, the raw u16 `AimCS` angles and weapon drop,
//! then the upper-body samples and optional firing sample. Each player
//! record ends with the spectator eye and recoil samples.

mod sections;
mod writer;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    io::Write,
};

use flate2::{Compression, write::ZlibEncoder};
use vibe_cs_domain::{
    REPLAY_MAX_EFFECT_RECORDS, REPLAY_MAX_FLAMES, REPLAY_MAX_FRAMES, REPLAY_MAX_PLAYER_RECORDS,
    REPLAY_MAX_WEAPON_FIRES, REPLAY_MAX_WEAPON_FIRES_PER_FRAME, ReplayPlayer,
    ReplayProjectilePhase, ReplaySmokeKeyframe,
};

use crate::{ApiResult, ReplayPayload};

use sections::{duck_step, input_mask, write_combat_events, write_motion, write_pose};
use writer::{Look, MAX_LOOKS, Strings, Writer, invalid, write_dynamic_props};

/// Magic, wire version (18) and codec (1 = zlib) prefix of every encoded ARPL stream.
pub const REPLAY_WIRE_HEADER: &[u8; 8] = b"ARPL\x12\0\x01\0";

/// Encodes one replay payload into the ARPL v18 binary wire format.
///
/// # Errors
/// Returns [`vibe_cs_domain::DomainError::Internal`] when the payload violates wire bounds
/// or compression fails.
pub fn encode_replay_binary(
    payload: &ReplayPayload,
) -> Result<Vec<u8>, vibe_cs_domain::DomainError> {
    encode_binary_replay(payload)
        .map_err(|error| vibe_cs_domain::DomainError::Internal(error.to_string()))
}

fn encode_binary_replay(payload: &ReplayPayload) -> ApiResult<Vec<u8>> {
    let dynamic_props = payload
        .fidelity
        .dynamic_props
        .as_deref()
        .unwrap_or_default();
    if (payload.frames.is_empty()
        && (!payload.he_detonations.is_empty()
            || !payload.bullet_traces.is_empty()
            || !dynamic_props.is_empty()))
        || payload.frames.len() > REPLAY_MAX_FRAMES
        || payload.fidelity.frame_count != payload.frames.len() as u64
        || !payload.fidelity.tick_rate.is_finite()
        || !(8.0..=1024.0).contains(&payload.fidelity.tick_rate)
        || payload.fidelity.positioned_event_count > REPLAY_MAX_EFFECT_RECORDS as u64
        || payload.frames.first().map_or(0, |frame| frame.tick) != payload.fidelity.start_tick
        || payload.frames.last().map_or(0, |frame| frame.tick) != payload.fidelity.end_tick
    {
        return Err(invalid("replay fidelity or frame bounds are invalid"));
    }
    if !vibe_cs_domain::valid_replay_dynamic_props(
        dynamic_props,
        payload.fidelity.start_tick,
        payload.fidelity.end_tick,
    ) {
        return Err(invalid("invalid replay dynamic prop table"));
    }
    let mut roster = Vec::<&ReplayPlayer>::new();
    let mut identities = HashMap::<&str, usize>::new();
    let mut strings = Strings::new();
    let mut looks = Vec::<Look>::new();
    let mut look_indices = HashMap::<Look, u16>::new();
    let (mut players, mut effects, mut fires, mut last_tick) = (0, 0, 0, None);
    for frame in &payload.frames {
        if last_tick.is_some_and(|tick| frame.tick <= tick)
            || frame.players.len() > 64
            || frame.projectiles.len() > 512
        {
            return Err(invalid("replay frame limits or tick order are invalid"));
        }
        let mut shot_tick = last_tick.unwrap_or(frame.tick);
        for shot in &frame.weapon_fires {
            if last_tick.is_some_and(|tick| shot.tick <= tick)
                || shot.tick < shot_tick
                || shot.tick > frame.tick
                || shot.weapon_item == 0
                || shot.weapon_item == u16::MAX
            {
                return Err(invalid("weapon fire is outside its frame or invalid"));
            }
            shot_tick = shot.tick;
        }
        if frame.weapon_fires.len() > REPLAY_MAX_WEAPON_FIRES_PER_FRAME {
            return Err(invalid("too many weapon fires in a replay frame"));
        }
        last_tick = Some(frame.tick);
        fires += frame.weapon_fires.len();
        players += frame.players.len();
        effects += frame.projectiles.len();
        if players > REPLAY_MAX_PLAYER_RECORDS
            || effects > REPLAY_MAX_EFFECT_RECORDS
            || fires > REPLAY_MAX_WEAPON_FIRES
        {
            return Err(invalid("replay aggregate record limit exceeded"));
        }
        let mut unique = HashSet::new();
        for player in &frame.players {
            if !matches!(player.team.as_str(), "A" | "B") || !unique.insert(&player.id) {
                return Err(invalid("replay player identities are not canonical"));
            }
            if let Some(index) = identities.get(player.id.as_str()).copied() {
                if roster[index].name != player.name || roster[index].team != player.team {
                    return Err(invalid("replay identity changes within the player table"));
                }
            } else {
                if roster.len() == 64 {
                    return Err(invalid("replay roster exceeds its bound"));
                }
                strings.add(&player.id)?;
                strings.add(&player.name)?;
                identities.insert(&player.id, roster.len());
                roster.push(player);
            }
            strings.add(&player.weapon)?;
            if let Some(pose) = &player.pose {
                if !pose.valid() {
                    return Err(invalid("replay pose is invalid"));
                }
                for sample in pose
                    .samples
                    .iter()
                    .chain(&pose.upper_body)
                    .chain(&pose.fire)
                    .chain(&pose.jump)
                    .chain(&pose.flinch)
                {
                    strings.add(&sample.clip)?;
                }
            }
            let look = Look::of(player)?;
            if let std::collections::hash_map::Entry::Vacant(entry) = look_indices.entry(look) {
                if looks.len() == MAX_LOOKS {
                    return Err(invalid("replay look palette exceeds its bound"));
                }
                entry.insert(
                    u16::try_from(looks.len()).map_err(|_| invalid("look index overflow"))?,
                );
                looks.push(look);
            }
        }
        let mut unique = HashSet::new();
        for effect in &frame.projectiles {
            if !unique.insert(&effect.id)
                || effect.start_tick > effect.end_tick
                || !effect.valid_angles()
                || effect.flames.len() > REPLAY_MAX_FLAMES
                || ((effect.smoke_field.is_some() || effect.smoke_color.is_some())
                    && (effect.phase != ReplayProjectilePhase::Effect || effect.kind != "smoke"))
            {
                return Err(invalid(
                    "replay projectile identities or lifetime are invalid",
                ));
            }
            strings.add(&effect.id)?;
            strings.add(&effect.kind)?;
            if let Some(owner) = &effect.owner_id {
                strings.add(owner)?;
            }
        }
        if let Some(bomb) = &frame.bomb {
            strings.add(&bomb.state)?;
            if let Some(carrier) = &bomb.carrier_id {
                strings.add(carrier)?;
            }
        }
    }
    for prop in dynamic_props {
        if let Some(name) = &prop.name {
            strings.add(name)?;
        }
    }
    let mut writer = Writer { bytes: Vec::new() };
    writer.json(&payload.cache)?;
    writer.json(&vibe_cs_domain::ReplayFidelityMetadata {
        mode: payload.fidelity.mode,
        tick_rate: payload.fidelity.tick_rate,
        frame_count: payload.fidelity.frame_count,
        positioned_event_count: payload.fidelity.positioned_event_count,
        start_tick: payload.fidelity.start_tick,
        end_tick: payload.fidelity.end_tick,
        dynamic_props: None,
    })?;
    writer
        .u16(u16::try_from(strings.values.len()).map_err(|_| invalid("string table overflow"))?)?;
    for value in &strings.values {
        writer.text(value)?;
    }
    writer.u16(u16::try_from(roster.len()).map_err(|_| invalid("roster overflow"))?)?;
    for player in &roster {
        writer.u16(strings.index(&player.id))?;
        writer.u16(strings.index(&player.name))?;
        writer.u8(u8::from(player.team == "B"))?;
    }
    writer.u16(u16::try_from(looks.len()).map_err(|_| invalid("look palette overflow"))?)?;
    for look in &looks {
        look.write(&mut writer)?;
    }
    writer.count(payload.frames.len())?;
    let mut player_positions = vec![[0; 3]; roster.len()];
    let mut projectile_positions = HashMap::<u16, [i32; 3]>::new();
    let mut previous_smoke = HashMap::<u16, &[ReplaySmokeKeyframe]>::new();
    let mut bomb_position = [0; 3];
    for frame in &payload.frames {
        writer.tick(frame.tick)?;
        writer
            .u8(u8::try_from(frame.players.len()).map_err(|_| invalid("player count overflow"))?)?;
        for player in &frame.players {
            let index = identities[player.id.as_str()];
            writer.u8(u8::try_from(index).map_err(|_| invalid("player index overflow"))?)?;
            writer.position(player.position, &mut player_positions[index])?;
            writer.angle(player.yaw)?;
            writer.angle(player.pitch)?;
            writer.u8(u8::try_from(player.health)
                .map_err(|_| invalid("replay health exceeds its bound"))?)?;
            writer.u8(u8::try_from(player.armor)
                .map_err(|_| invalid("replay armor exceeds its bound"))?)?;
            writer.u8(u8::from(player.alive))?;
            writer.u16(strings.index(&player.weapon))?;
            writer.u16(input_mask(player.input))?;
            writer.u16(look_indices[&Look::of(player)?])?;
            writer.u8(duck_step(player.duck))?;
            write_motion(&mut writer, player.motion, frame.tick)?;
            write_pose(&mut writer, &strings, player.pose.as_ref())?;
            sections::write_view(&mut writer, player.view.as_deref(), player_positions[index])?;
        }
        writer.u16(
            u16::try_from(frame.projectiles.len())
                .map_err(|_| invalid("projectile count overflow"))?,
        )?;
        for projectile in &frame.projectiles {
            let id = strings.index(&projectile.id);
            writer.u16(id)?;
            writer.u16(strings.index(&projectile.kind))?;
            writer.u16(strings.optional_index(projectile.owner_id.as_deref()))?;
            writer.u8(u8::from(projectile.active)
                | (u8::from(projectile.masks_vision) << 1)
                | (u8::from(projectile.phase == ReplayProjectilePhase::Effect) << 2)
                | (u8::from(projectile.smoke_color.is_some()) << 3)
                | (u8::from(projectile.angles.is_some()) << 4))?;
            if let Some(color) = projectile.smoke_color {
                writer.push(&color)?;
            }
            writer.position(
                projectile.position,
                projectile_positions.entry(id).or_insert([0; 3]),
            )?;
            if let Some(angles) = projectile.angles {
                for angle in angles {
                    writer.angle(f64::from(angle))?;
                }
            }
            if projectile
                .radius
                .is_some_and(|radius| !radius.is_finite() || !(0.0..=4096.0).contains(&radius))
            {
                return Err(invalid("replay effect radius is invalid"));
            }
            #[allow(
                clippy::cast_possible_truncation,
                reason = "bounded illustrative/evidence radius encoded as f32"
            )]
            let radius = projectile.radius.map_or(f32::NAN, |radius| radius as f32);
            writer.push(&radius.to_le_bytes())?;
            writer.tick(projectile.start_tick)?;
            writer.tick(projectile.end_tick)?;
            writer.u8(u8::try_from(projectile.flames.len())
                .map_err(|_| invalid("flame count overflow"))?)?;
            let mut flame = projectile_positions[&id];
            for position in &projectile.flames {
                writer.position(*position, &mut flame)?;
            }
            if let Some(field) = projectile.smoke_field.as_deref() {
                let previous = previous_smoke.insert(id, field);
                if previous.is_some_and(|old| std::ptr::eq(old, field) || old == field) {
                    writer.u16(u16::MAX - 1)?;
                } else {
                    vibe_cs_domain::smoke_field_size(field).map_err(invalid)?;
                    writer.u16(
                        u16::try_from(field.len())
                            .map_err(|_| invalid("too many smoke keyframes"))?,
                    )?;
                    sections::write_smoke(&mut writer, field)?;
                }
            } else {
                previous_smoke.remove(&id);
                writer.u16(u16::MAX)?;
            }
        }
        writer.u8(u8::from(frame.bomb.is_some()))?;
        if let Some(bomb) = &frame.bomb {
            writer.position(bomb.position, &mut bomb_position)?;
            writer.u16(strings.index(&bomb.state))?;
            writer.u16(strings.optional_index(bomb.carrier_id.as_deref()))?;
        }
    }
    writer.count(fires)?;
    for shot in payload.frames.iter().flat_map(|frame| &frame.weapon_fires) {
        let index = identities
            .get(shot.player_id.as_str())
            .ok_or_else(|| invalid("weapon fire refers to an unknown player"))?;
        writer.tick(shot.tick)?;
        writer.u8(u8::try_from(*index).map_err(|_| invalid("player index overflow"))?)?;
        writer.u16(shot.weapon_item)?;
        writer.u8(u8::from(shot.silenced)
            | (u8::from(shot.weapon_entity.is_some()) << 1)
            | (u8::from(shot.ray.is_some()) << 2))?;
        if let Some(handle) = shot.weapon_entity {
            if !vibe_cs_domain::valid_replay_weapon_entity(handle) {
                return Err(invalid("invalid weapon fire entity handle"));
            }
            writer.push(&handle.to_le_bytes()[..3])?;
        }
        if let Some(ray) = shot.ray {
            if !ray.is_finite() {
                return Err(invalid("invalid weapon fire ray"));
            }
            for value in ray.origin.into_iter().chain([ray.pitch, ray.yaw]) {
                writer.push(&value.to_le_bytes())?;
            }
        }
    }
    if !vibe_cs_domain::valid_he_detonations(
        &payload.he_detonations,
        payload.fidelity.start_tick,
        payload.fidelity.end_tick,
        payload.fidelity.tick_rate,
    ) {
        return Err(invalid("invalid HE detonation table"));
    }
    writer.count(payload.he_detonations.len())?;
    for event in &payload.he_detonations {
        writer.tick(event.tick)?;
        writer.push(&event.entity_id.to_le_bytes())?;
        for value in event.position {
            #[allow(clippy::cast_possible_truncation)]
            let coordinate = value as f32;
            writer.push(&coordinate.to_le_bytes())?;
        }
    }
    if !vibe_cs_domain::valid_bullet_traces(
        &payload.bullet_traces,
        payload.fidelity.start_tick,
        payload.fidelity.end_tick,
        payload.fidelity.tick_rate,
    ) {
        return Err(invalid("invalid bullet trace table"));
    }
    writer.count(payload.bullet_traces.len())?;
    for trace in &payload.bullet_traces {
        writer.tick(trace.tick)?;
        for coordinate in trace.start.into_iter().chain(trace.end) {
            writer.push(&coordinate.to_le_bytes())?;
        }
    }
    write_combat_events(&mut writer, payload, &identities)?;
    write_dynamic_props(&mut writer, dynamic_props, &strings)?;
    let mut header = REPLAY_WIRE_HEADER.to_vec();
    header.extend_from_slice(
        &u32::try_from(writer.bytes.len())
            .map_err(|_| invalid("replay payload overflow"))?
            .to_le_bytes(),
    );
    header.extend_from_slice(&crc32fast::hash(&writer.bytes).to_le_bytes());
    let mut compressor = ZlibEncoder::new(header, Compression::new(3));
    compressor
        .write_all(&writer.bytes)
        .map_err(|_| invalid("replay compression failed"))?;
    compressor
        .finish()
        .map_err(|_| invalid("replay compression failed"))
}
