use std::collections::HashMap;

use vibe_cs_domain::{ReplayGrenadeKind, ReplayInputState, ReplayMotion, ReplayRagdoll};

use crate::{ApiResult, ReplayPayload};

use super::writer::{Writer, invalid};

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the crouch amount is validated to 0..=1 before 1/255 quantization"
)]
pub(super) fn duck_step(duck: f32) -> u8 {
    (duck * 255.0).round() as u8
}

pub(super) fn input_mask(input: Option<ReplayInputState>) -> u16 {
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
pub(super) fn write_motion(
    writer: &mut Writer,
    motion: Option<ReplayMotion>,
    tick: u64,
) -> ApiResult<()> {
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

pub(super) fn write_combat_events(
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
