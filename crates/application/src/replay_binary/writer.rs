use std::collections::HashMap;

use axum::http::StatusCode;
use vibe_cs_domain::{
    ReplayDynamicProp, ReplayDynamicPropKind, ReplayInventory, ReplayPaint, ReplayPlayer,
    ReplaySide,
};

use crate::{ApiError, ApiResult};

pub(super) const MAX_BYTES: usize = 128 * 1024 * 1024;
pub(super) const MAX_TEXT: usize = 512;
pub(super) const MAX_STRINGS: usize = 16_384;
pub(super) const MAX_LOOKS: usize = 16_384;

pub(super) fn invalid(message: &str) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_replay", message)
}

pub(super) struct Writer {
    pub(super) bytes: Vec<u8>,
}
impl Writer {
    pub(super) fn push(&mut self, bytes: &[u8]) -> ApiResult<()> {
        if self.bytes.len().saturating_add(bytes.len()) > MAX_BYTES {
            return Err(invalid("replay exceeds the 128 MiB wire budget"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    pub(super) fn u8(&mut self, value: u8) -> ApiResult<()> {
        self.push(&[value])
    }
    pub(super) fn u16(&mut self, value: u16) -> ApiResult<()> {
        self.push(&value.to_le_bytes())
    }
    pub(super) fn tick(&mut self, value: u64) -> ApiResult<()> {
        self.push(
            &u32::try_from(value)
                .map_err(|_| invalid("replay tick exceeds Source range"))?
                .to_le_bytes(),
        )
    }
    pub(super) fn count(&mut self, value: usize) -> ApiResult<()> {
        self.tick(u64::try_from(value).map_err(|_| invalid("replay count overflow"))?)
    }
    pub(super) fn text(&mut self, value: &str) -> ApiResult<()> {
        if value.len() > MAX_TEXT {
            return Err(invalid("replay text exceeds its bound"));
        }
        self.u16(u16::try_from(value.len()).map_err(|_| invalid("replay string overflow"))?)?;
        self.push(value.as_bytes())
    }
    pub(super) fn json(&mut self, value: &impl serde::Serialize) -> ApiResult<()> {
        let bytes = serde_json::to_vec(value)
            .map_err(|_| invalid("replay metadata serialization failed"))?;
        if bytes.len() > 64 * 1024 {
            return Err(invalid("replay metadata exceeds its bound"));
        }
        self.count(bytes.len())?;
        self.push(&bytes)
    }
    pub(super) fn delta(&mut self, value: i32, previous: &mut i32) -> ApiResult<()> {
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
    pub(super) fn position(
        &mut self,
        position: [f64; 3],
        previous: &mut [i32; 3],
    ) -> ApiResult<()> {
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
    pub(super) fn angle(&mut self, value: f64) -> ApiResult<()> {
        if !value.is_finite() || value.abs() > 360.0 {
            return Err(invalid("replay contains an invalid angle"));
        }
        let value = (value + 180.0).rem_euclid(360.0) - 180.0;
        self.push(&((value * 128.0).round() as i16).to_le_bytes())
    }
}

pub(super) struct Strings<'a> {
    pub(super) values: Vec<&'a str>,
    indices: HashMap<&'a str, u16>,
}

pub(super) fn write_dynamic_props(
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
    pub(super) fn new() -> Self {
        Self {
            values: Vec::new(),
            indices: HashMap::new(),
        }
    }
    pub(super) fn add(&mut self, value: &'a str) -> ApiResult<()> {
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
    pub(super) fn index(&self, value: &str) -> u16 {
        self.indices[value]
    }
    pub(super) fn optional_index(&self, value: Option<&str>) -> u16 {
        value.map_or(u16::MAX, |value| self.index(value))
    }
}

/// Per-sample player appearance that repeats across most records.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Look<'a> {
    side: Option<ReplaySide>,
    character: Option<u16>,
    weapon_item: Option<u16>,
    paint: Option<(u32, u32, u32)>,
    inventory: Option<&'a ReplayInventory>,
}

impl<'a> Look<'a> {
    pub(super) fn of(player: &'a ReplayPlayer) -> ApiResult<Self> {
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

    pub(super) fn write(self, writer: &mut Writer) -> ApiResult<()> {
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
