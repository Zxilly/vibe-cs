//! ARPL v14, the only whole-replay wire: shared identities/strings, a palette of
//! player looks (side, character, active weapon item and paint) and a bounded
//! zlib payload. Coordinates use 1/16-unit deltas; angles use 1/128 degree;
//! the crouch amount uses 1/255 steps. Inferno flames are deltas chained from
//! their effect position.
use std::{
    collections::{HashMap, HashSet},
    io::Write,
};

use axum::http::StatusCode;
use flate2::{Compression, write::ZlibEncoder};
use vibe_cs_domain::{
    REPLAY_MAX_EFFECT_RECORDS, REPLAY_MAX_FLAMES, REPLAY_MAX_FRAMES, REPLAY_MAX_PLAYER_RECORDS,
    REPLAY_MAX_WEAPON_FIRES, REPLAY_MAX_WEAPON_FIRES_PER_FRAME, ReplayDynamicProp,
    ReplayDynamicPropKind, ReplayGrenadeKind, ReplayInputState, ReplayInventory, ReplayMotion,
    ReplayPaint, ReplayPlayer, ReplayProjectilePhase, ReplayRagdoll, ReplaySide,
    ReplaySmokeKeyframe,
};

use crate::{ApiError, ApiResult, ReplayPayload};

const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_TEXT: usize = 512;
const MAX_STRINGS: usize = 16_384;
const MAX_LOOKS: usize = 16_384;

fn invalid(message: &str) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_replay", message)
}

struct Writer {
    bytes: Vec<u8>,
}
impl Writer {
    fn push(&mut self, bytes: &[u8]) -> ApiResult<()> {
        if self.bytes.len().saturating_add(bytes.len()) > MAX_BYTES {
            return Err(invalid("replay exceeds the 128 MiB wire budget"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    fn u8(&mut self, value: u8) -> ApiResult<()> {
        self.push(&[value])
    }
    fn u16(&mut self, value: u16) -> ApiResult<()> {
        self.push(&value.to_le_bytes())
    }
    fn tick(&mut self, value: u64) -> ApiResult<()> {
        self.push(
            &u32::try_from(value)
                .map_err(|_| invalid("replay tick exceeds Source range"))?
                .to_le_bytes(),
        )
    }
    fn count(&mut self, value: usize) -> ApiResult<()> {
        self.tick(u64::try_from(value).map_err(|_| invalid("replay count overflow"))?)
    }
    fn text(&mut self, value: &str) -> ApiResult<()> {
        if value.len() > MAX_TEXT {
            return Err(invalid("replay text exceeds its bound"));
        }
        self.u16(u16::try_from(value.len()).map_err(|_| invalid("replay string overflow"))?)?;
        self.push(value.as_bytes())
    }
    fn json(&mut self, value: &impl serde::Serialize) -> ApiResult<()> {
        let bytes = serde_json::to_vec(value)
            .map_err(|_| invalid("replay metadata serialization failed"))?;
        if bytes.len() > 64 * 1024 {
            return Err(invalid("replay metadata exceeds its bound"));
        }
        self.count(bytes.len())?;
        self.push(&bytes)
    }
    fn delta(&mut self, value: i32, previous: &mut i32) -> ApiResult<()> {
        let difference = i64::from(value) - i64::from(*previous);
        let mut encoded = u32::try_from((difference << 1) ^ (difference >> 63))
            .map_err(|_| invalid("replay coordinate delta overflow"))?;
        while encoded >= 128 {
            self.u8(u8::try_from(encoded & 127).expect("seven bits") | 128)?;
            encoded >>= 7;
        }
        self.u8(u8::try_from(encoded).expect("seven bits"))?;
        *previous = value;
        Ok(())
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "finite coordinates are bounded before 1/16-unit quantization"
    )]
    fn position(&mut self, position: [f64; 3], previous: &mut [i32; 3]) -> ApiResult<()> {
        for (value, previous) in position.into_iter().zip(previous) {
            if !value.is_finite() || value.abs() > 1_000_000.0 {
                return Err(invalid("replay contains an invalid coordinate"));
            }
            self.delta((value * 16.0).round() as i32, previous)?;
        }
        Ok(())
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "angle normalized to [-180,180] before fixed-point conversion"
    )]
    fn angle(&mut self, value: f64) -> ApiResult<()> {
        if !value.is_finite() || value.abs() > 360.0 {
            return Err(invalid("replay contains an invalid angle"));
        }
        let value = (value + 180.0).rem_euclid(360.0) - 180.0;
        self.push(&((value * 128.0).round() as i16).to_le_bytes())
    }
}

struct Strings<'a> {
    values: Vec<&'a str>,
    indices: HashMap<&'a str, u16>,
}

fn write_dynamic_props(
    writer: &mut Writer,
    props: &[ReplayDynamicProp],
    strings: &Strings<'_>,
) -> ApiResult<()> {
    writer.u16(u16::try_from(props.len()).map_err(|_| invalid("dynamic prop count overflow"))?)?;
    for prop in props {
        let door = prop.kind == ReplayDynamicPropKind::RotatingDoor;
        writer.push(&prop.id.to_le_bytes())?;
        writer.u8(u8::from(door))?;
        writer.u16(strings.optional_index(prop.name.as_deref()))?;
        for value in prop.spawn_origin.into_iter().chain(prop.spawn_angles) {
            writer.push(&value.to_le_bytes())?;
        }
        writer.count(prop.states.len())?;
        for state in &prop.states {
            writer.tick(u64::from(state.tick))?;
            if door {
                writer.u8(u8::from(state.interpolate))?;
                for angle in state.angles {
                    writer.push(&angle.to_le_bytes())?;
                }
            } else {
                writer.u8(u8::from(state.intact))?;
            }
        }
    }
    Ok(())
}
impl<'a> Strings<'a> {
    fn new() -> Self {
        Self {
            values: Vec::new(),
            indices: HashMap::new(),
        }
    }
    fn add(&mut self, value: &'a str) -> ApiResult<()> {
        if value.len() > MAX_TEXT {
            return Err(invalid("replay text exceeds its bound"));
        }
        if !self.indices.contains_key(value) {
            if self.values.len() >= MAX_STRINGS {
                return Err(invalid("replay string table exceeds its bound"));
            }
            let index = u16::try_from(self.values.len())
                .map_err(|_| invalid("replay string index overflow"))?;
            self.values.push(value);
            self.indices.insert(value, index);
        }
        Ok(())
    }
    fn index(&self, value: &str) -> u16 {
        self.indices[value]
    }
    fn optional_index(&self, value: Option<&str>) -> u16 {
        value.map_or(u16::MAX, |value| self.index(value))
    }
}

/// Per-sample player appearance that repeats across most records.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Look<'a> {
    side: Option<ReplaySide>,
    character: Option<u16>,
    weapon_item: Option<u16>,
    paint: Option<(u32, u32, u32)>,
    inventory: Option<&'a ReplayInventory>,
}

impl<'a> Look<'a> {
    fn of(player: &'a ReplayPlayer) -> ApiResult<Self> {
        if !(0.0..=1.0).contains(&player.duck) {
            return Err(invalid("replay crouch amount is outside 0..=1"));
        }
        let paint = player
            .weapon_paint
            .map(|ReplayPaint { kit, seed, wear }| {
                if kit == 0 || !(0.0..=1.0).contains(&wear) {
                    return Err(invalid("replay weapon paint is invalid"));
                }
                Ok((kit, seed, wear.to_bits()))
            })
            .transpose()?;
        Ok(Self {
            side: player.side,
            character: player.character,
            weapon_item: player.weapon_item,
            paint,
            inventory: player.inventory.as_deref(),
        })
    }

    fn write(self, writer: &mut Writer) -> ApiResult<()> {
        writer.u8(match self.side {
            None => 0,
            Some(ReplaySide::T) => 1,
            Some(ReplaySide::Ct) => 2,
        })?;
        writer.u16(self.character.unwrap_or(u16::MAX))?;
        writer.u16(self.weapon_item.unwrap_or(u16::MAX))?;
        writer.u8(u8::from(self.paint.is_some()))?;
        if let Some((kit, seed, wear)) = self.paint {
            writer.push(&kit.to_le_bytes())?;
            writer.push(&seed.to_le_bytes())?;
            writer.push(&wear.to_le_bytes())?;
        }
        writer.json(&self.inventory)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the crouch amount is validated to 0..=1 before 1/255 quantization"
)]
fn duck_step(duck: f32) -> u8 {
    (duck * 255.0).round() as u8
}

fn input_mask(input: Option<ReplayInputState>) -> u16 {
    input.map_or(u16::MAX, |input| {
        u16::from(input.forward)
            | (u16::from(input.left) << 1)
            | (u16::from(input.backward) << 2)
            | (u16::from(input.right) << 3)
            | (u16::from(input.jump) << 4)
            | (u16::from(input.crouch) << 5)
            | (u16::from(input.walk) << 6)
            | (u16::from(input.reload) << 7)
            | (u16::from(input.fire) << 8)
            | (u16::from(input.secondary_fire) << 9)
    })
}

fn optional_flag(flag: Option<bool>) -> u8 {
    flag.map_or(0, |value| 1 + u8::from(value))
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "motion fields are range-checked before fixed-point conversion"
)]
fn write_motion(writer: &mut Writer, motion: Option<ReplayMotion>, tick: u64) -> ApiResult<()> {
    let Some(motion) = motion else {
        return writer.u8(0);
    };
    if !motion.valid_at_tick(tick) {
        return Err(invalid("invalid replay motion"));
    }
    writer.u8(16
        | optional_flag(motion.airborne)
        | (u8::from(motion.planting) << 2)
        | (u8::from(motion.defusing) << 3)
        | (optional_flag(motion.reloading) << 5))?;
    let punch = [
        (motion.aim_punch_pitch * 128.0).round() as i16,
        (motion.aim_punch_yaw * 128.0).round() as i16,
    ];
    let settings = optional_flag(motion.left_handed)
        | (u8::from(motion.viewmodel_fov.is_some()) << 2)
        | (u8::from(motion.view_punch.is_some()) << 3)
        | (u8::from(motion.pawn_entity.is_some()) << 4);
    let flags = u16::from(motion.scoped)
        | (u16::from(motion.on_ladder) << 1)
        | (u16::from(motion.needs_bolt_action) << 2)
        | (u16::from(motion.pin_pulled) << 3)
        | (u16::from(motion.zoom_level) << 4)
        | (u16::from(optional_flag(motion.silencer_on)) << 6)
        | (u16::from(motion.fov_override.is_some()) << 8)
        | (u16::from(motion.throw_strength.is_some()) << 9)
        | (u16::from(motion.active_weapon_ammo.is_some()) << 10)
        | (u16::from(motion.active_weapon_entity.is_some()) << 11)
        | (u16::from(punch != [0, 0]) << 12)
        | (u16::from(motion.flash_remaining > 0.0 || motion.flash_max_alpha > 0.0) << 13)
        | (u16::from(motion.eye_offset_z.is_some()) << 14)
        | (u16::from(settings != 0) << 15);
    writer.u16(flags)?;
    if let Some(fov) = motion.fov_override {
        writer.u8(fov)?;
    }
    if let Some(strength) = motion.throw_strength {
        writer.u8(duck_step(strength))?;
    }
    if let Some(ammo) = motion.active_weapon_ammo {
        writer.u16(ammo)?;
    }
    if let Some(handle) = motion.active_weapon_entity {
        writer.push(&handle.to_le_bytes()[..3])?;
    }
    if punch != [0, 0] {
        for angle in punch {
            writer.push(&angle.to_le_bytes())?;
        }
    }
    if flags & (1 << 13) != 0 {
        writer.push(&motion.flash_remaining.to_le_bytes())?;
        writer.u8(motion.flash_max_alpha.round() as u8)?;
        writer.tick(motion.flash_onset_tick.unwrap_or(u64::from(u32::MAX)))?;
    }
    if let Some(z) = motion.eye_offset_z {
        writer.u16((z * 256.0).round() as u16)?;
    }
    if settings != 0 {
        writer.u8(settings)?;
        if let Some(fov) = motion.viewmodel_fov {
            writer.u16((fov * 256.0).round() as u16)?;
        }
        if let Some(angles) = motion.view_punch {
            for angle in angles {
                writer.push(&((angle * 128.0).round() as i16).to_le_bytes())?;
            }
        }
        if let Some(handle) = motion.pawn_entity {
            writer.push(&handle.to_le_bytes()[..3])?;
        }
    }
    Ok(())
}

fn write_ragdoll(writer: &mut Writer, ragdoll: &ReplayRagdoll) -> ApiResult<()> {
    let vectors = [
        ragdoll.attacker_position,
        ragdoll.ragdoll_origin,
        ragdoll.ragdoll_velocity,
        ragdoll.ragdoll_force,
        ragdoll.impact_position,
    ];
    let flags = vectors
        .iter()
        .enumerate()
        .fold(0, |flags, (index, vector)| {
            flags | (u16::from(vector.is_some()) << index)
        })
        | (u16::from(ragdoll.force_bone.is_some()) << 5)
        | (u16::from(ragdoll.death_yaw.is_some()) << 6)
        | (u16::from(ragdoll.death_pose.is_some()) << 7)
        | (u16::from(ragdoll.death_frame.is_some()) << 8)
        | (u16::from(ragdoll.force_is_direction) << 9);
    writer.u16(flags)?;
    for vector in std::iter::once(ragdoll.victim_position).chain(vectors.into_iter().flatten()) {
        for axis in vector {
            writer.push(&axis.to_le_bytes())?;
        }
    }
    if let Some(bone) = ragdoll.force_bone {
        writer.push(&bone.to_le_bytes())?;
    }
    if let Some(yaw) = ragdoll.death_yaw {
        writer.push(&yaw.to_le_bytes())?;
    }
    for pose in [ragdoll.death_pose, ragdoll.death_frame]
        .into_iter()
        .flatten()
    {
        writer.push(&pose.to_le_bytes())?;
    }
    Ok(())
}

fn write_combat_events(
    writer: &mut Writer,
    payload: &ReplayPayload,
    identities: &HashMap<&str, usize>,
) -> ApiResult<()> {
    if !vibe_cs_domain::valid_replay_combat_events(
        &payload.hurt_events,
        &payload.death_events,
        &payload.grenade_throw_events,
        [payload.fidelity.start_tick, payload.fidelity.end_tick],
        |id| identities.contains_key(id),
    ) {
        return Err(invalid("invalid replay combat event table"));
    }
    let actor = |id: &str| u8::try_from(identities[id]).expect("validated roster");
    let attacker = |id: Option<&str>| id.map_or(u8::MAX, actor);
    writer.count(payload.hurt_events.len())?;
    for event in &payload.hurt_events {
        writer.tick(event.tick)?;
        writer.u8(actor(&event.victim_player_id))?;
        writer.u8(attacker(event.attacker_player_id.as_deref()))?;
        writer.u8(event.hitgroup)?;
        writer.u16(event.damage)?;
        writer.u16(event.armor_damage)?;
    }
    writer.count(payload.death_events.len())?;
    for event in &payload.death_events {
        writer.tick(event.tick)?;
        writer.u8(actor(&event.victim_player_id))?;
        writer.u8(attacker(event.attacker_player_id.as_deref()))?;
        writer.u16(event.weapon_item.unwrap_or(0))?;
        writer.u8(event.hitgroup.unwrap_or(u8::MAX))?;
        writer.u8(event.penetrated)?;
        writer.u8(u8::from(event.headshot)
            | (u8::from(event.noscope) << 1)
            | (u8::from(event.throughsmoke) << 2)
            | (u8::from(event.ragdoll.is_some()) << 3))?;
        if let Some(ragdoll) = &event.ragdoll {
            write_ragdoll(writer, ragdoll)?;
        }
    }
    writer.count(payload.grenade_throw_events.len())?;
    for event in &payload.grenade_throw_events {
        writer.tick(event.tick)?;
        writer.u8(actor(&event.player_id))?;
        let kind = match event.kind {
            ReplayGrenadeKind::Flash => 0,
            ReplayGrenadeKind::He => 1,
            ReplayGrenadeKind::Smoke => 2,
            ReplayGrenadeKind::Molotov => 3,
            ReplayGrenadeKind::Decoy => 4,
            ReplayGrenadeKind::Incendiary => 5,
        };
        writer.u8(kind | if event.strength.is_some() { 8 } else { 0 })?;
        if let Some(strength) = event.strength {
            writer.u8(duck_step(strength))?;
        }
    }
    Ok(())
}

/// Magic, wire version (14) and codec (1 = zlib) prefix of every encoded ARPL stream.
pub const REPLAY_WIRE_HEADER: &[u8; 8] = b"ARPL\x0e\0\x01\0";

/// Encodes one replay payload into the ARPL v14 binary wire format.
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
                | (u8::from(projectile.smoke_color.is_some()) << 3))?;
            if let Some(color) = projectile.smoke_color {
                writer.push(&color)?;
            }
            writer.position(
                projectile.position,
                projectile_positions.entry(id).or_insert([0; 3]),
            )?;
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
                    for keyframe in field {
                        writer.tick(keyframe.tick)?;
                        writer.push(&keyframe.server_tick.to_le_bytes())?;
                        writer.count(keyframe.cells.len())?;
                        writer.push(&keyframe.cells)?;
                    }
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
        writer.u8(u8::from(shot.silenced) | (u8::from(shot.weapon_entity.is_some()) << 1))?;
        if let Some(handle) = shot.weapon_entity {
            if !vibe_cs_domain::valid_replay_weapon_entity(handle) {
                return Err(invalid("invalid weapon fire entity handle"));
            }
            writer.push(&handle.to_le_bytes()[..3])?;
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
    let mut compressor = ZlibEncoder::new(header, Compression::new(2));
    compressor
        .write_all(&writer.bytes)
        .map_err(|_| invalid("replay compression failed"))?;
    compressor
        .finish()
        .map_err(|_| invalid("replay compression failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_cs_domain::{
        ReplayArtifact, ReplayBomb, ReplayDeathEvent, ReplayDynamicPropState,
        ReplayFidelityMetadata, ReplayFidelityMode, ReplayFrame, ReplayGrenadeThrowEvent,
        ReplayHurtEvent, ReplayInventoryItem, ReplayProjectile, ReplayWeaponFire,
    };

    fn fixture_dynamic_props() -> Vec<ReplayDynamicProp> {
        let state = |tick, intact, angles, interpolate| ReplayDynamicPropState {
            tick,
            intact,
            angles,
            interpolate,
        };
        let breakable_angles = [0.0, -11.499_939, 0.0];
        let door_angles = [2.0, 179.0, -4.0];
        vec![
            ReplayDynamicProp {
                id: 101,
                kind: ReplayDynamicPropKind::Breakable,
                spawn_origin: [-1919.0, -269.84375, -72.0],
                spawn_angles: breakable_angles,
                name: None,
                states: vec![
                    state(8, true, breakable_angles, false),
                    state(11, false, breakable_angles, false),
                    state(24, true, breakable_angles, false),
                ],
            },
            ReplayDynamicProp {
                id: 415,
                kind: ReplayDynamicPropKind::RotatingDoor,
                spawn_origin: [100.0, 200.0, -100.0],
                spawn_angles: door_angles,
                name: Some("control_door".to_owned()),
                states: vec![
                    state(8, true, door_angles, false),
                    state(12, true, [4.0, -179.0, 2.0], true),
                    state(24, true, door_angles, false),
                ],
            },
        ]
    }

    fn payload(artifact: ReplayArtifact) -> ReplayPayload {
        ReplayPayload {
            he_detonations: artifact.he_detonations,
            bullet_traces: artifact.bullet_traces,
            hurt_events: artifact.hurt_events,
            death_events: artifact.death_events,
            grenade_throw_events: artifact.grenade_throw_events,
            frames: artifact.frames,
            fidelity: artifact.fidelity,
            cache: crate::ReplayCacheMetadata {
                state: crate::ReplayCacheState::Generated,
                key: None,
                bytes: 0,
                generated_at: None,
                repaired: false,
                reason: None,
            },
        }
    }

    fn fixture() -> ReplayPayload {
        let mut player = ReplayPlayer {
            id: "76561198000000001".to_owned(),
            name: "Player".to_owned(),
            team: "A".to_owned(),
            position: [-1000.0, 64.0, 32.0],
            yaw: 179.0,
            pitch: -32.0,
            health: 100,
            armor: 50,
            alive: true,
            weapon: "ak47".to_owned(),
            input: Some(ReplayInputState {
                forward: true,
                fire: true,
                ..ReplayInputState::default()
            }),
            side: Some(ReplaySide::T),
            character: Some(5036),
            duck: 0.0,
            weapon_item: Some(7),
            weapon_paint: Some(ReplayPaint {
                kit: 724,
                seed: 512,
                wear: 0.125,
            }),
            motion: Some(ReplayMotion {
                airborne: Some(true),
                planting: false,
                defusing: false,
                flash_remaining: 1.25,
                reloading: Some(false),
                flash_max_alpha: 193.0,
                flash_onset_tick: Some(7),
                scoped: true,
                zoom_level: 2,
                fov_override: Some(15),
                on_ladder: true,
                silencer_on: Some(false),
                needs_bolt_action: true,
                pin_pulled: true,
                throw_strength: Some(0.5),
                active_weapon_ammo: Some(0),
                active_weapon_entity: Some(0x1_4321),
                pawn_entity: Some(0x4_0002),
                aim_punch_pitch: -2.125,
                aim_punch_yaw: 0.25,
                view_punch: Some([-0.5, 0.0, 1.0]),
                eye_offset_z: Some(51.75),
                left_handed: Some(true),
                viewmodel_fov: Some(68.0),
            }),
            inventory: Some(
                ReplayInventory {
                    weapons: vec![ReplayInventoryItem {
                        item: 7,
                        active: true,
                        attributes: vec![[113, 5_342]],
                        name: Some("Test AK".to_owned()),
                    }],
                    glove: Some(ReplayInventoryItem {
                        item: 5_030,
                        active: false,
                        attributes: vec![],
                        name: None,
                    }),
                    mesh_group_mask: Some("2".to_owned()),
                }
                .into(),
            ),
        };
        let mut other = ReplayPlayer {
            id: "76561198000000002".to_owned(),
            name: "Other".to_owned(),
            team: "B".to_owned(),
            position: [500.0, -250.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            health: 100,
            armor: 0,
            alive: true,
            weapon: "flashbang".to_owned(),
            input: None,
            side: Some(ReplaySide::Ct),
            character: Some(5037),
            duck: 1.0,
            weapon_item: Some(43),
            weapon_paint: None,
            motion: None,
            inventory: None,
        };
        let flight = ReplayProjectile {
            id: "projectile:42:3".to_owned(),
            owner_id: Some(player.id.clone()),
            kind: "smoke".to_owned(),
            phase: ReplayProjectilePhase::Flying,
            start_tick: 8,
            end_tick: 15,
            position: [1.0, 2.0, 3.0],
            active: true,
            radius: None,
            masks_vision: false,
            flames: Vec::new(),
            smoke_field: None,
            smoke_color: None,
        };
        let mut effect = ReplayProjectile {
            id: "effect:smoke:id:42:16".to_owned(),
            phase: ReplayProjectilePhase::Effect,
            start_tick: 16,
            end_tick: 64,
            position: [4.0, 5.0, 0.0],
            radius: Some(144.0),
            masks_vision: true,
            smoke_field: Some(
                [ReplaySmokeKeyframe {
                    tick: 16,
                    server_tick: 980,
                    cells: vec![0, 2, 2, 0, 255, 128, 46, 134, 1, 0, 32],
                }]
                .into(),
            ),
            smoke_color: Some([180, 129, 50]),
            ..flight.clone()
        };
        let mut inferno = ReplayProjectile {
            id: "effect:inferno:id:109:16".to_owned(),
            kind: "inferno".to_owned(),
            phase: ReplayProjectilePhase::Effect,
            start_tick: 16,
            end_tick: 400,
            position: [-200.0, 300.0, -40.0],
            radius: Some(150.0),
            flames: vec![[-210.0, 290.5, -40.0], [-180.25, 310.0, -38.0]],
            smoke_field: None,
            ..flight.clone()
        };
        let mut frames = vec![ReplayFrame {
            tick: 8,
            players: vec![player.clone(), other.clone()],
            projectiles: vec![flight],
            weapon_fires: Vec::new(),
            bomb: None,
        }];
        player.position = [-999.9375, 65.0, 31.9375];
        player.yaw = -179.0;
        player.pitch = 45.0;
        player.duck = 0.5;
        player.motion.as_mut().unwrap().reloading = Some(true);
        other.character = None;
        let bomb = ReplayBomb {
            position: [4.0, 5.0, 0.0],
            state: "planted".to_owned(),
            carrier_id: None,
        };
        frames.push(ReplayFrame {
            tick: 16,
            players: vec![player.clone(), other.clone()],
            projectiles: vec![effect.clone(), inferno.clone()],
            weapon_fires: vec![
                ReplayWeaponFire {
                    player_id: player.id.clone(),
                    tick: 10,
                    weapon_item: 7,
                    silenced: false,
                    weapon_entity: Some(0x1_4321),
                },
                ReplayWeaponFire {
                    player_id: other.id.clone(),
                    tick: 10,
                    weapon_item: 61,
                    silenced: true,
                    weapon_entity: None,
                },
                ReplayWeaponFire {
                    player_id: player.id.clone(),
                    tick: 16,
                    weapon_item: 7,
                    silenced: false,
                    weapon_entity: Some(0x1_4321),
                },
            ],
            bomb: Some(bomb.clone()),
        });
        player.duck = 1.0;
        player.motion.as_mut().unwrap().reloading = None;
        other.alive = false;
        other.side = None;
        other.weapon_item = None;
        inferno.flames.push([-195.0, 330.0, -39.5]);
        effect.smoke_color = Some([75, 127, 155]);
        frames.push(ReplayFrame {
            tick: 24,
            players: vec![player, other],
            projectiles: vec![effect, inferno],
            weapon_fires: Vec::new(),
            bomb: Some(bomb),
        });
        payload(ReplayArtifact {
            hurt_events: vec![ReplayHurtEvent {
                tick: 10,
                victim_player_id: "76561198000000002".into(),
                attacker_player_id: Some("76561198000000001".into()),
                hitgroup: 1,
                damage: 100,
                armor_damage: 8,
                headshot: true,
            }],
            death_events: vec![ReplayDeathEvent {
                tick: 10,
                victim_player_id: "76561198000000002".into(),
                attacker_player_id: Some("76561198000000001".into()),
                weapon_item: Some(7),
                hitgroup: Some(1),
                headshot: true,
                penetrated: 2,
                noscope: false,
                throughsmoke: true,
                ragdoll: Some(ReplayRagdoll {
                    victim_position: [42.03125, -12.015_625, 64.125],
                    attacker_position: Some([40.25, -10.5, 64.]),
                    ragdoll_origin: Some([42.125, -12., 63.]),
                    ragdoll_velocity: Some([120., 3., -36.]),
                    ragdoll_force: Some([24., -20., 71.5]),
                    force_is_direction: false,
                    impact_position: Some([41.75, -12., 128.125]),
                    force_bone: Some(6),
                    death_yaw: Some(-97.25),
                    death_pose: Some(15),
                    death_frame: Some(3),
                }),
            }],
            grenade_throw_events: vec![ReplayGrenadeThrowEvent {
                tick: 9,
                player_id: "76561198000000002".into(),
                kind: ReplayGrenadeKind::Smoke,
                strength: Some(0.5),
            }],
            bullet_traces: vec![
                vibe_cs_domain::ReplayBulletTrace {
                    tick: 4,
                    start: [1.5, 2., 3.],
                    end: [4., 5., -6.25],
                },
                vibe_cs_domain::ReplayBulletTrace {
                    tick: 11,
                    start: [7., 8., 9.],
                    end: [10., 11., 12.],
                },
                vibe_cs_domain::ReplayBulletTrace {
                    tick: 11,
                    start: [7., 8., 9.],
                    end: [-13., 14., 15.],
                },
            ],
            he_detonations: vec![
                vibe_cs_domain::ReplayHeDetonation {
                    tick: 4,
                    entity_id: 148,
                    position: [-664.75, -930.71875, -191.5625],
                },
                vibe_cs_domain::ReplayHeDetonation {
                    tick: 16,
                    entity_id: 201,
                    position: [12., 24., 36.],
                },
            ],
            fidelity: ReplayFidelityMetadata {
                dynamic_props: Some(fixture_dynamic_props()),
                mode: ReplayFidelityMode::Hybrid,
                tick_rate: 64.0,
                frame_count: 3,
                positioned_event_count: 1,
                start_tick: 8,
                end_tick: 24,
            },
            frames,
        })
    }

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
    fn v14_contains_one_versioned_compressed_envelope() {
        let bytes = encode_binary_replay(&fixture()).unwrap();
        assert_eq!(&bytes[..8], b"ARPL\x0e\0\x01\0");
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
    fn export_v14_browser_fixture() {
        std::fs::write(
            std::env::var("VIBE_ARPL_FIXTURE").unwrap(),
            encode_binary_replay(&fixture()).unwrap(),
        )
        .unwrap();
    }

    #[test]
    #[ignore = "requires the Cologne Mirage replay_probe JSON and an output location"]
    fn export_real_v14_for_browser() {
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
            "ARPL v14 wire={} inflated={inflated}; v11 wire baseline={V11_WIRE_BYTES}",
            bytes.len()
        );
        assert!(bytes.len() * 100 <= V11_WIRE_BYTES * 115);
        assert!((inflated as usize) < MAX_BYTES);
        std::fs::write(std::env::var("VIBE_DENSE_REPLAY_BINARY").unwrap(), bytes).unwrap();
    }
}
