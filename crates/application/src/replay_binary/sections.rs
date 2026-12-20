use std::collections::HashMap;

use vibe_cs_domain::{
    ReplayGrenadeKind, ReplayInputState, ReplayMotion, ReplayPose, ReplayPoseSample, ReplayRagdoll,
};

use crate::{ApiResult, ReplayPayload};

use super::writer::{Strings, Writer, invalid};

/// The caller has validated the grid bounds and non-overlap. Predict each
/// cell from its last explicit value in this grenade, even across a gap.
/// Keeping the differences together lets zlib compress stationary regions.
pub(super) fn write_smoke(
    writer: &mut Writer,
    field: &[vibe_cs_domain::ReplaySmokeKeyframe],
) -> ApiResult<()> {
    let mut last = vec![0_u8; 32 * 32 * 32];
    let mut spans = Vec::new();
    let mut deltas = Vec::new();
    writer.count(field.iter().map(|frame| frame.cells.len()).sum())?;
    for frame in field {
        spans.clear();
        deltas.clear();
        let mut cells = frame.cells.as_slice();
        let mut end = 0;
        let mut span_count = 0_u16;
        while let Some((&[lo, hi, a, b], rest)) = cells.split_first_chunk::<4>() {
            let start = usize::from(u16::from_le_bytes([lo, hi]) & 0x7fff);
            let count = usize::from(u16::from_le_bytes([a, b]));
            let (values, tail) = rest.split_at(count);
            cells = tail;
            if let (Ok(gap), 1..=127) = (u8::try_from(start - end), count) {
                spans.extend_from_slice(&[a | (hi & 0x80), gap]);
            } else {
                spans.extend_from_slice(&[0, lo, hi, a, b]);
            }
            span_count += 1;
            end = start + count;
            for (&value, previous) in values.iter().zip(&mut last[start..end]) {
                deltas.push(value.wrapping_sub(*previous));
                *previous = value;
            }
        }
        writer.tick(frame.tick)?;
        writer.push(&frame.server_tick.to_le_bytes())?;
        writer.u16(span_count)?;
        writer.u16(u16::try_from(deltas.len()).expect("validated 32³ smoke field"))?;
        writer.push(&deltas)?;
        writer.push(&spans)?;
    }
    Ok(())
}

const POSE_COUNT_MASK: u8 = 0x1f;
const POSE_VELOCITY: u8 = 1 << 5;
const POSE_AIM: u8 = 1 << 6;
const POSE_LAYERS: u8 = 1 << 7;
const LAYERS_ADDITIVE: u8 = 1 << 5;
const LAYERS_BODY_YAW: u8 = 1 << 6;
const LAYERS_FIRE: u8 = 1 << 7;

fn write_pose_sample(
    writer: &mut Writer,
    strings: &Strings<'_>,
    sample: &ReplayPoseSample,
) -> ApiResult<()> {
    writer.u16(strings.index(&sample.clip))?;
    writer.u16(sample.phase)?;
    writer.u16(sample.weight)
}

/// Writes the pose after motion. Bit 7 adds a second header after the optional
/// velocity and aim. Its low five bits count upper-body samples. The remaining
/// flags add the full-body additive layers, skeleton yaw and firing sample.
/// Callers validate the pose with [`ReplayPose::valid`] and intern its clips.
#[allow(
    clippy::cast_possible_truncation,
    reason = "velocity is range-checked against i16 after 1/16 quantization"
)]
pub(super) fn write_pose(
    writer: &mut Writer,
    strings: &Strings<'_>,
    pose: Option<&ReplayPose>,
) -> ApiResult<()> {
    let Some(pose) = pose else {
        return writer.u8(0);
    };
    let count = u8::try_from(pose.samples.len())
        .ok()
        .filter(|count| *count != 0 && *count <= POSE_COUNT_MASK)
        .ok_or_else(|| invalid("pose sample count overflow"))?;
    let flag = |present: bool, bit: u8| if present { bit } else { 0 };
    let layers = u8::try_from(pose.upper_body.len()).expect("validated upper-body sample count")
        | flag(
            !pose.jump.is_empty() || !pose.flinch.is_empty(),
            LAYERS_ADDITIVE,
        )
        | flag(pose.body_yaw.is_some(), LAYERS_BODY_YAW)
        | flag(pose.fire.is_some(), LAYERS_FIRE);
    writer.u8(count
        | flag(pose.velocity.is_some(), POSE_VELOCITY)
        | flag(pose.aim.is_some(), POSE_AIM)
        | flag(layers != 0, POSE_LAYERS))?;
    for sample in &pose.samples {
        write_pose_sample(writer, strings, sample)?;
    }
    if let Some(velocity) = pose.velocity {
        for axis in velocity {
            let step = (f64::from(axis) * 16.0).round();
            if !(f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&step) {
                return Err(invalid("pose velocity exceeds its bound"));
            }
            writer.push(&(step as i16).to_le_bytes())?;
        }
    }
    if let Some(aim) = pose.aim {
        writer.u16(aim.yaw)?;
        writer.u16(aim.pitch)?;
        writer.u8(aim.weapon_drop)?;
        writer.u8(aim.crouch)?;
    }
    if layers != 0 {
        writer.u8(layers)?;
        for sample in &pose.upper_body {
            write_pose_sample(writer, strings, sample)?;
        }
    }
    if layers & LAYERS_ADDITIVE != 0 {
        for layer in [&pose.jump, &pose.flinch] {
            writer.u8(u8::try_from(layer.len()).expect("validated additive sample count"))?;
            for sample in layer {
                write_pose_sample(writer, strings, sample)?;
            }
        }
    }
    if let Some(yaw) = pose.body_yaw {
        writer.angle(f64::from(yaw))?;
    }
    if let Some(fire) = &pose.fire {
        write_pose_sample(writer, strings, fire)?;
    }
    Ok(())
}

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
        | (optional_flag(motion.reloading) << 5)
        | (u8::from(motion.weapon_inspect.is_some()) << 7))?;
    let punch = [
        (motion.aim_punch_pitch * 128.0).round() as i16,
        (motion.aim_punch_yaw * 128.0).round() as i16,
    ];
    let settings = optional_flag(motion.left_handed)
        | (u8::from(motion.viewmodel_fov.is_some()) << 2)
        | (u8::from(motion.view_punch.is_some()) << 3)
        | (u8::from(motion.pawn_entity.is_some()) << 4)
        | (u8::from(motion.viewmodel_offset.is_some()) << 5)
        | (u8::from(motion.weapon_switch_tick.is_some()) << 6)
        | (u8::from(motion.stride_phase.is_some()) << 7);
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
        if let Some(offset) = motion.viewmodel_offset {
            for component in offset {
                writer.push(&((component * 256.0).round() as i16).to_le_bytes())?;
            }
        }
        if let Some(switched) = motion.weapon_switch_tick {
            writer.u16((tick - switched) as u16 | (u16::from(motion.weapon_draw_alt) << 8))?;
        }
        if let Some(phase) = motion.stride_phase {
            writer.u16(phase)?;
        }
    }
    if let Some((start, step)) = motion.weapon_inspect {
        writer.u16((tick - start) as u16)?;
        writer.u16(step)?;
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
            | (u8::from(event.ragdoll.is_some()) << 3)
            | (u8::from(!event.dropped_weapons.is_empty()) << 4))?;
        if let Some(ragdoll) = &event.ragdoll {
            write_ragdoll(writer, ragdoll)?;
        }
        if !event.dropped_weapons.is_empty() {
            writer.u8(u8::try_from(event.dropped_weapons.len()).expect("bounded death drops"))?;
            for weapon in &event.dropped_weapons {
                writer.u16(weapon.weapon_item)?;
                writer.push(&weapon.weapon_entity.to_le_bytes())?;
                writer.tick(weapon.end_tick.unwrap_or(0))?;
                writer.u16(u16::try_from(weapon.samples.len()).expect("bounded drop samples"))?;
                for sample in &weapon.samples {
                    writer.tick(sample.tick)?;
                    for component in sample.position.into_iter().chain(sample.angles) {
                        writer.push(&component.to_le_bytes())?;
                    }
                }
            }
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

/// Eye deltas have a private predictor. They must never perturb the next
/// world snapshot. Recoil starts from zero on each segment, in 1/1024 degrees.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded by ReplayView::valid"
)]
pub(super) fn write_view(
    writer: &mut Writer,
    view: Option<&vibe_cs_domain::ReplayView>,
    mut position: [i32; 3],
) -> ApiResult<()> {
    let Some(view) = view else {
        return writer.u8(0);
    };
    if !view.valid() {
        return Err(invalid("invalid spectator samples"));
    }
    writer.u8(view.eyes.len() as u8 | (u8::from(!view.kicks.is_empty()) << 4))?;
    for eye in &view.eyes {
        writer.u8(eye.offset)?;
        writer.position(eye.position.map(f64::from), &mut position)?;
        writer.u16((eye.eye_z * 256.0).round() as u16)?;
        writer.angle(f64::from(eye.pitch))?;
        writer.angle(f64::from(eye.yaw))?;
    }
    if !view.kicks.is_empty() {
        writer.u8(view.kicks.len() as u8)?;
        let mut angles = [0; 5];
        for key in &view.kicks {
            writer.u16(key.time)?;
            for (value, prev) in key.angles.into_iter().zip(&mut angles) {
                writer.delta((value * 1024.).round() as i32, prev)?;
            }
        }
    }
    Ok(())
}
