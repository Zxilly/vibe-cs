//! ARPL v11, the only whole-replay wire: shared identities/strings, a palette of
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
    REPLAY_MAX_WEAPON_FIRES, REPLAY_MAX_WEAPON_FIRES_PER_FRAME, ReplayInputState, ReplayInventory,
    ReplayPaint, ReplayPlayer, ReplayProjectilePhase, ReplaySide, ReplaySmokeKeyframe,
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

pub(crate) async fn encode_replay_response(payload: ReplayPayload) -> ApiResult<Vec<u8>> {
    tokio::task::spawn_blocking(move || encode_binary_replay(&payload))
        .await
        .map_err(|error| {
            tracing::error!(%error, "replay encoder task failed");
            invalid("replay encoder task failed")
        })?
}

fn encode_binary_replay(payload: &ReplayPayload) -> ApiResult<Vec<u8>> {
    if (payload.frames.is_empty()
        && (!payload.he_detonations.is_empty() || !payload.bullet_traces.is_empty()))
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
    let mut writer = Writer { bytes: Vec::new() };
    writer.json(&payload.cache)?;
    writer.json(&payload.fidelity)?;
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
            if let Some(motion) = player.motion {
                if !(0.0..=60.0).contains(&motion.flash_remaining) {
                    return Err(invalid("replay flash duration is invalid"));
                }
                let airborne = motion.airborne.map_or(0, |value| 1 + u8::from(value));
                writer.u8(16
                    | airborne
                    | (u8::from(motion.planting) << 2)
                    | (u8::from(motion.defusing) << 3)
                    | (motion.reloading.map_or(0, |value| 1 + u8::from(value)) << 5))?;
                writer.push(&motion.flash_remaining.to_le_bytes())?;
            } else {
                writer.u8(0)?;
            }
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
    let mut header = b"ARPL\x0b\0\x01\0".to_vec();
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
        ReplayArtifact, ReplayBomb, ReplayFidelityMetadata, ReplayFidelityMode, ReplayFrame,
        ReplayInventoryItem, ReplayMotion, ReplayProjectile, ReplayWeaponFire,
    };

    fn payload(artifact: ReplayArtifact) -> ReplayPayload {
        ReplayPayload {
            he_detonations: artifact.he_detonations,
            bullet_traces: artifact.bullet_traces,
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
                },
                ReplayWeaponFire {
                    player_id: other.id.clone(),
                    tick: 10,
                    weapon_item: 61,
                },
                ReplayWeaponFire {
                    player_id: player.id.clone(),
                    tick: 16,
                    weapon_item: 7,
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
    fn v11_contains_one_versioned_compressed_envelope() {
        let bytes = encode_binary_replay(&fixture()).unwrap();
        assert_eq!(&bytes[..8], b"ARPL\x0b\0\x01\0");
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
    fn export_v11_browser_fixture() {
        std::fs::write(
            std::env::var("VIBE_ARPL_FIXTURE").unwrap(),
            encode_binary_replay(&fixture()).unwrap(),
        )
        .unwrap();
    }

    #[test]
    #[ignore = "requires a real dense replay JSON and an output location"]
    fn export_real_v11_for_browser() {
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
        let bytes = encode_binary_replay(&payload(replay)).unwrap();
        eprintln!("real replay: ARPL v11={} bytes", bytes.len());
        std::fs::write(std::env::var("VIBE_DENSE_REPLAY_BINARY").unwrap(), bytes).unwrap();
    }
}
