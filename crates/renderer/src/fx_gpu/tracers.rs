//! Authentic CS2 flying bullet tracer ribbons (`materials/effects/spark.vtex_c` + `.vpcf_c`
//! `tracerRifle` / `tracerPistol` / `tracerSniper` profiles) and weapon tracer cadence rules.
//!
//! Matches `968dc392:apps/web/src/domain/scene3d/combatEffects.ts` (`combatShotHasTracer` + `tracer()`).

use glam::Vec3;

use super::{
    CombatFxSystem,
    geometry::range_sample,
    sprite_sheet::append_tapered_ribbon_quad,
    types::{MAX_SPRITE_QUADS, TracerInput},
};

const TRACER_MAX_SEC: f32 = 0.11;
const TRACER_MIN_SEC: f32 = 0.06;
const TRACER_DEFAULT_SPEED: f32 = 18_000.0;
const TRACER_BASE_TAIL_SEC: f32 = 0.055;
const TRACER_MIN_LEN: f32 = 0.01;
const TRACER_TAIL_DELAY_SEC: f32 = 0.042;
const TRACER_HEAD_LEAD_MARGIN_SEC: f32 = 0.028;
const TRACER_MIN_HEAD_FRAC: f32 = 0.025;
const TRACER_ALPHA_REF: f32 = 0.656_863;
const TRACER_WIDTH_SCALE: f32 = 1.42;
const TRACER_DEFAULT_RADIUS_SCALE: f32 = 0.5;
const TRACER_DEFAULT_TINT: [f32; 3] = [2.4, 0.72, 0.17];
const RIFLE_TRACER_CADENCE: u32 = 3;

const ITEM_AK47: u32 = 7;
const ITEM_AUG: u32 = 8;
const ITEM_AWP: u32 = 9;
const ITEM_FAMAS: u32 = 10;
const ITEM_G3SG1: u32 = 11;
const ITEM_GALIL: u32 = 13;
const ITEM_M4A4: u32 = 16;
const ITEM_MP5SD: u32 = 23;
const ITEM_SCAR20: u32 = 38;
const ITEM_SG553: u32 = 39;
const ITEM_SSG08: u32 = 40;
const ITEM_M4A1S: u32 = 60;
const ITEM_USPS: u32 = 61;

fn is_pistol_item(item: u32) -> bool {
    matches!(item, 1 | 2 | 3 | 4 | 30 | 32 | 36 | 61 | 63 | 64)
}

fn is_sniper_item(item: u32) -> bool {
    matches!(item, ITEM_AWP | ITEM_SSG08 | ITEM_SCAR20 | ITEM_G3SG1)
}

fn is_auto_rifle_cadence(item: u32) -> bool {
    matches!(
        item,
        ITEM_AK47 | ITEM_M4A4 | ITEM_M4A1S | ITEM_FAMAS | ITEM_GALIL | ITEM_AUG | ITEM_SG553
    )
}

/// Returns whether a CS2 shot emits a visible bullet tracer (silenced weapons emit none;
/// automatic rifles follow CS2's 1-in-3 cadence; snipers/pistols show every shot).
#[must_use]
pub fn combat_shot_has_tracer(
    weapon_item_def: Option<u32>,
    suppressed: bool,
    shot_index: Option<u32>,
) -> bool {
    let item_suppressed =
        weapon_item_def.is_some_and(|id| matches!(id, ITEM_M4A1S | ITEM_USPS | ITEM_MP5SD));
    if suppressed || item_suppressed {
        return false;
    }
    let cadence = weapon_item_def.map_or(1, |id| {
        if is_auto_rifle_cadence(id) {
            RIFLE_TRACER_CADENCE
        } else {
            1
        }
    });
    shot_index.unwrap_or(0).is_multiple_of(cadence)
}

/// Computes the instantaneous `(tail_world, head_world, alpha_fade)` of a flying CS2 tracer at `age_sec`.
#[must_use]
pub fn evaluate_tracer_segment(
    start: Vec3,
    end: Vec3,
    age_sec: f32,
    speed: f32,
    trail_time: Option<f32>,
    max_trail_len: Option<f32>,
) -> Option<(Vec3, Vec3, f32)> {
    if age_sec < 0.0 || age_sec >= TRACER_MAX_SEC {
        return None;
    }
    let length = (end - start).length();
    if length <= TRACER_MIN_LEN {
        return None;
    }
    let safe_speed = speed.max(500.0);
    let lifetime =
        (length / safe_speed + TRACER_BASE_TAIL_SEC).clamp(TRACER_MIN_SEC, TRACER_MAX_SEC);
    if age_sec >= lifetime {
        return None;
    }
    let tail_denom = (lifetime - TRACER_TAIL_DELAY_SEC).max(1e-4);
    let head_denom = (lifetime - TRACER_HEAD_LEAD_MARGIN_SEC).max(1e-4);
    let tail_t = ((age_sec - TRACER_TAIL_DELAY_SEC) / tail_denom).clamp(0.0, 1.0);
    let head_t = (age_sec / head_denom)
        .clamp(0.0, 1.0)
        .max(TRACER_MIN_HEAD_FRAC);
    if head_t <= tail_t + 1e-4 {
        return None;
    }
    let mut a = start.lerp(end, tail_t);
    let b = start.lerp(end, head_t);
    if let Some(tt) = trail_time {
        let mut reach = safe_speed * tt.max(0.001);
        if let Some(cap) = max_trail_len
            && cap > 0.0
        {
            reach = reach.min(cap);
        }
        let span = a.distance(b);
        if span > reach && span > 1e-4 {
            a = a.lerp(b, 1.0 - reach / span);
        }
    }
    let life_frac = (age_sec / lifetime).clamp(0.0, 1.0);
    let fade = 1.0 - life_frac.powi(4);
    if fade <= 0.002 {
        return None;
    }
    Some((a, b, fade))
}

impl CombatFxSystem {
    pub(super) fn append_tracer_quads(&mut self, eye_pos: Vec3) {
        let tracers: Vec<TracerInput> = self.tracers.clone();
        for tr in tracers {
            if self.cpu_sprite_indices.len() / 6 >= MAX_SPRITE_QUADS {
                break;
            }
            if !combat_shot_has_tracer(tr.weapon_item_def, tr.suppressed, tr.shot_index) {
                continue;
            }
            let item = tr.weapon_item_def.unwrap_or(ITEM_AK47);
            let profile_key = if is_pistol_item(item) {
                "tracerPistol"
            } else if is_sniper_item(item) {
                "tracerSniper"
            } else {
                "tracerRifle"
            };
            let profile = self.profiles.get(profile_key);
            let speed = profile
                .and_then(|p| p.speed)
                .map_or(TRACER_DEFAULT_SPEED, |r| r[0]);
            let trail_time = profile
                .and_then(|p| p.trail_time)
                .map(|r| f32::midpoint(r[0], r[1]));
            let max_trail = profile.and_then(|p| p.max_trail_length);
            let Some((tail, head, fade)) = evaluate_tracer_segment(
                tr.start_world,
                tr.end_world,
                tr.age_sec,
                speed,
                trail_time,
                max_trail,
            ) else {
                continue;
            };
            let half_w = profile
                .and_then(|p| p.radius_scale)
                .unwrap_or(TRACER_DEFAULT_RADIUS_SCALE)
                * TRACER_WIDTH_SCALE;
            let tint = profile
                .and_then(|p| p.color)
                .map_or(TRACER_DEFAULT_TINT, |c| {
                    [
                        TRACER_DEFAULT_TINT[0] * (c[0][0] / 255.0),
                        TRACER_DEFAULT_TINT[1] * (c[0][1] / 255.0),
                        TRACER_DEFAULT_TINT[2] * (c[0][2] / 255.0),
                    ]
                });
            let alpha_scale = profile.and_then(|p| p.alpha).map_or(1.0, |r| {
                range_sample(Some(r), [TRACER_ALPHA_REF, TRACER_ALPHA_REF], 0) / TRACER_ALPHA_REF
            });
            let alpha = (alpha_scale * fade).clamp(0.0, 1.0);
            append_tapered_ribbon_quad(
                &mut self.cpu_sprite_verts,
                &mut self.cpu_sprite_indices,
                tail,
                head,
                eye_pos,
                half_w,
                0.22,
                [0.0, 0.0, 1.0, 1.0],
                [tint[0], tint[1], tint[2], alpha],
                [0.0, 0.0, 0.0, 0.0],
            );
        }
    }
}
