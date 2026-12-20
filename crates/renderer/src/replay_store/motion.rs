use super::{
    Result,
    wire::{Reader, require},
};
use crate::RenderPlayerState;

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Motion {
    flags: u8,
    state: u16,
    pub(super) weapon_entity: Option<u32>,
    pub(super) weapon_switch_tick: Option<u32>,
    pub(super) weapon_draw_alt: bool,
    pub(super) weapon_inspect: Option<(u32, u16)>,
    pub(super) stride_phase: Option<u16>,
    pub(super) pawn_entity: Option<u32>,
    ammo: Option<u16>,
    throw_strength: Option<u8>,
    pin_transition_tick: Option<u32>,
    pub(super) aim_punch: [f32; 2],
    pub(super) view_punch: Option<[f32; 3]>,
    pub(super) eye_offset_z: Option<f32>,
    flash_remaining: f32,
    flash_alpha: u8,
    pub(super) flash_onset: Option<u32>,
    left_handed: bool,
    viewmodel_fov: Option<f32>,
    viewmodel_offset: Option<[i16; 3]>,
}

pub(super) fn bit(flags: u16, index: u32) -> bool {
    flags & (1 << index) != 0
}

fn nullable_flag(value: u8) -> Result<Option<bool>> {
    require(value < 3, "nullable motion flag")?;
    Ok((value != 0).then_some(value == 2))
}

impl Motion {
    pub(super) fn read(reader: &mut Reader<'_>, tick: u32) -> Result<Self> {
        let flags = reader.u8()?;
        if flags == 0 {
            return Ok(Self::default());
        }
        require(flags & 16 != 0, "motion flags")?;
        nullable_flag(flags & 3)?;
        nullable_flag((flags >> 5) & 3)?;
        let state = reader.u16()?;
        require((state >> 4) & 3 != 3, "zoom level")?;
        nullable_flag(((state >> 6) & 3) as u8)?;
        if bit(state, 8) {
            require((1..=180).contains(&reader.u8()?), "FOV override")?;
        }
        let throw_strength = reader.optional(bit(state, 9), Reader::u8)?;
        let ammo = reader.optional(bit(state, 10), Reader::u16)?;
        let weapon_entity = reader.optional(bit(state, 11), Reader::handle)?;
        let aim_punch = if bit(state, 12) {
            [reader.angle()?, reader.angle()?]
        } else {
            [0.0; 2]
        };
        let (mut flash_remaining, mut flash_alpha, mut flash_onset) = (0.0, 0, None);
        if bit(state, 13) {
            flash_remaining = reader.f32()?;
            flash_alpha = reader.u8()?;
            let onset = reader.u32()?;
            flash_onset = (onset != u32::MAX).then_some(onset);
            require(
                (0.0..=60.0).contains(&flash_remaining)
                    && flash_onset.is_none_or(|onset| onset <= tick && flash_remaining > 0.0),
                "flash motion",
            )?;
        }
        let eye_offset_z = reader.optional(bit(state, 14), |r| Ok(f32::from(r.u16()?) / 256.0))?;
        require(eye_offset_z.is_none_or(|z| z <= 128.0), "eye height")?;
        let settings = reader.optional(bit(state, 15), Reader::u8)?.unwrap_or(0);
        let left_handed = nullable_flag(settings & 3)? == Some(true);
        let viewmodel_fov =
            reader.optional(settings & 4 != 0, |r| Ok(f32::from(r.u16()?) / 256.0))?;
        require(
            viewmodel_fov.is_none_or(|fov| (1.0..=180.0).contains(&fov)),
            "viewmodel FOV",
        )?;
        let view_punch = reader.optional(settings & 8 != 0, |r| {
            Ok([r.angle()?, r.angle()?, r.angle()?])
        })?;
        let pawn_entity = reader.optional(settings & 16 != 0, Reader::handle)?;
        let viewmodel_offset =
            reader.optional(settings & 32 != 0, |r| Ok([r.i16()?, r.i16()?, r.i16()?]))?;
        let (weapon_switch_tick, weapon_draw_alt) = if settings & 64 != 0 {
            let deploy = reader.u16()?;
            let age = u32::from(deploy & 0xff);
            require(
                deploy <= 0x1ff && age <= tick && weapon_entity.is_some(),
                "weapon switch",
            )?;
            (Some(tick - age), deploy & 0x100 != 0)
        } else {
            (None, false)
        };
        let stride_phase = reader.optional(settings & 128 != 0, Reader::u16)?;
        let weapon_inspect = reader.optional(flags & 128 != 0, |r| {
            let age = u32::from(r.u16()?);
            let step = r.u16()?;
            require(
                age <= tick
                    && step > 0
                    && weapon_entity.is_some()
                    && weapon_switch_tick.is_none_or(|switched| tick - age >= switched),
                "weapon inspect",
            )?;
            Ok((tick - age, step))
        })?;
        Ok(Self {
            flags,
            state,
            weapon_entity,
            weapon_switch_tick,
            weapon_draw_alt,
            weapon_inspect,
            stride_phase,
            pawn_entity,
            ammo,
            throw_strength,
            pin_transition_tick: None,
            aim_punch,
            view_punch,
            eye_offset_z,
            flash_remaining,
            flash_alpha,
            flash_onset,
            left_handed,
            viewmodel_fov,
            viewmodel_offset,
        })
    }

    pub(super) fn airborne(self) -> Option<bool> {
        let flag = self.flags & 3;
        (flag != 0).then_some(flag == 2)
    }

    // The packet selector preserves pin transitions. Carry their clock through
    // later packets of this grenade so a paused seek reads the same clip age.
    pub(super) fn observe_pin(&mut self, previous: Self, tick: u32) {
        if self.pawn_entity == previous.pawn_entity
            && self.weapon_entity.is_some()
            && self.weapon_entity == previous.weapon_entity
        {
            self.pin_transition_tick = if bit(self.state, 3) == bit(previous.state, 3) {
                previous.pin_transition_tick
            } else {
                Some(tick)
            };
        }
    }

    pub(super) fn apply_weapon(self, player: &mut RenderPlayerState) {
        player.needs_bolt_action = bit(self.state, 2);
        player.pin_pulled = bit(self.state, 3);
        player.pin_transition_tick = self.pin_transition_tick.map(f64::from);
        player.zoom_level = ((self.state >> 4) & 3) as u8;
        let silencer = (self.state >> 6) & 3;
        player.silencer_on = (silencer != 0).then_some(silencer == 2);

        player.reloading = (self.flags >> 5) & 3 == 2;
        player.active_weapon_ammo = self.ammo.map(u32::from);
        player.active_weapon_entity = self.weapon_entity.map(u64::from);
        player.weapon_switch_tick = self.weapon_switch_tick.map(f64::from);
        player.weapon_draw_alt = self.weapon_draw_alt;
        player.throw_strength = self.throw_strength.map(|value| f32::from(value) / 255.0);
    }

    pub(super) fn apply(self, player: &mut RenderPlayerState) {
        player.on_ladder = bit(self.state, 1);
        player.planting = self.flags & 4 != 0;
        player.defusing = self.flags & 8 != 0;
        player.left_handed = self.left_handed;
        player.viewmodel_fov = self.viewmodel_fov;
        player.viewmodel_offset = self
            .viewmodel_offset
            .map(|v| v.map(|x| f32::from(x) / 256.0));
    }

    pub(super) fn apply_flash(
        self,
        player: &mut RenderPlayerState,
        sample: u32,
        tick: f64,
        tick_rate: f64,
    ) {
        // A dated flash can start between retained samples, before the packet supplying its tail.
        let elapsed = ((tick.floor() - f64::from(sample)) / tick_rate) as f32;
        player.flash_remaining = (self.flash_remaining - elapsed).max(0.0);
        player.flash_max_alpha = f32::from(self.flash_alpha);
        player.flash_alpha = player.flash_max_alpha;
        player.flash_onset_tick = self
            .flash_onset
            .filter(|_| player.flash_remaining > 0.0)
            .map(f64::from);
        player.flash_duration = player.flash_onset_tick.map_or(0.0, |onset| {
            (f64::from(self.flash_remaining) + (f64::from(sample) - onset) / tick_rate).max(0.0)
                as f32
        });
    }
}

#[test]
fn grenade_pin_clock_follows_the_weapon_and_resets_on_a_different_life() {
    let held = Motion {
        pawn_entity: Some(11),
        weapon_entity: Some(28),
        ..Default::default()
    };
    let mut pulled = Motion { state: 8, ..held };
    pulled.observe_pin(held, 100);
    let mut later = Motion { state: 8, ..held };
    later.observe_pin(pulled, 116);
    assert_eq!(later.pin_transition_tick, Some(100));
    let mut released = held;
    released.observe_pin(later, 132);
    assert_eq!(released.pin_transition_tick, Some(132));
    for mut switched in [
        Motion {
            weapon_entity: Some(29),
            ..held
        },
        Motion {
            pawn_entity: Some(12),
            ..held
        },
    ] {
        switched.observe_pin(pulled, 132);
        assert_eq!(switched.pin_transition_tick, None);
    }
}
