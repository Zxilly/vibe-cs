use glam::Vec3;

use super::types::{DAMPING_REF_HZ, FIRE_MOTION_STEP};
use crate::decals_gpu::WorldCollisionBvh;

// ── Exact CS2 Hermite Curves, Motion Damping & Deterministic RNG (`968dc392`) ──

pub(super) fn fire_curve(keys: &[(f32, f32, f32)], age: f32) -> f32 {
    let mut left = keys[0];
    if age <= left.0 {
        return left.1;
    }
    for &right in &keys[1..] {
        if age <= right.0 {
            let duration = (right.0 - left.0).max(1e-6);
            let t = (age - left.0) / duration;
            return lerp(left.1, right.1, t * t * (3.0 - 2.0 * t))
                + duration * t * (1.0 - t) * (left.2 * (1.0 - t) - right.2 * t);
        }
        left = right;
    }
    left.1
}

pub(super) fn fire_step_damping(per_ref_step: f32) -> f32 {
    per_ref_step.powf(DAMPING_REF_HZ * FIRE_MOTION_STEP)
}

pub(super) fn fire_movement(elapsed: f32, velocity: f32, acceleration: f32, damping: f32) -> f32 {
    if elapsed <= 0.0 {
        return 0.0;
    }
    let steps = (elapsed / FIRE_MOTION_STEP).floor();
    let decay = damping.powf(steps);
    let sum = (1.0 - decay) / (1.0 - damping);
    let terminal_step = acceleration * FIRE_MOTION_STEP * FIRE_MOTION_STEP / (1.0 - damping);
    let initial_step = velocity * FIRE_MOTION_STEP - terminal_step;
    let partial = elapsed / FIRE_MOTION_STEP - steps;
    terminal_step * (steps + partial) + initial_step * damping * (sum + decay * partial)
}

pub(super) fn emission_count(age: f32, rate: f32, taper: f32) -> f32 {
    let q = (age - taper).clamp(0.0, 1.0);
    rate * (age.min(taper) + q * (1.0 - 0.5 * q))
}

pub(super) fn emission_time(cycle: f32, phase: f32, rate: f32, taper: f32) -> f32 {
    let count = (cycle - phase) / rate;
    if count < taper {
        count
    } else {
        taper + 1.0 - (1.0 - 2.0 * (count - taper)).max(0.0).sqrt()
    }
}

pub(super) fn gas_alpha_reference(age: f32) -> f32 {
    if age < 7.0 {
        return 0.001;
    }
    let curve = |sx: f32, sy: f32, ex: f32, ey: f32, s0: f32, s1: f32| {
        let dur = ex - sx;
        let t = ((age - sx) / dur).clamp(0.0, 1.0);
        let h = t * t * (3.0 - 2.0 * t);
        lerp(sy, ey, h) + t * (1.0 - t) * lerp(s0, -s1, t) * dur
    };
    let extra = if age < 7.399_256 {
        curve(7.0, 0.999, 7.399_256, 0.356_872, -1.608_31, -1.009)
    } else {
        curve(7.399_256, 0.356_872, 8.0, -0.01, -1.009, -0.610_697)
    };
    (1.0 - extra).clamp(0.0, 1.0)
}

pub(super) fn srgb_unit_to_linear(v: f32) -> f32 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn srgb_u8_to_linear(v: f32) -> f32 {
    srgb_unit_to_linear(v / 255.0)
}

pub(super) fn ease_out(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

pub(super) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub(super) fn project_to_ground(pos: Vec3, bvh: Option<&WorldCollisionBvh>) -> Vec3 {
    let Some(bvh) = bvh else {
        return pos;
    };
    bvh.ground_below(pos, 18.0, 96.0)
        .map_or(pos, |hit| hit.point + Vec3::Y * 0.5)
}

pub(super) fn fire_lifecycle_fade(age_sec: f32, duration_sec: f32) -> f32 {
    if age_sec < 0.0 || duration_sec <= 0.0 || age_sec >= duration_sec {
        return 0.0;
    }
    let ramp = smoothstep(0.0, 0.25, age_sec);
    let fade_start = (duration_sec - 1.1).max(0.4);
    let tail = 1.0 - smoothstep(fade_start, duration_sec, age_sec);
    (ramp * tail).clamp(0.0, 1.0)
}

pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn mix_seed(id: u64, salt: u32) -> u32 {
    (id as u32)
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(salt.wrapping_mul(0x85EB_CA6B))
}

pub(super) fn flame_seed(pos: Vec3, fire_id: u64, salt: u32) -> f32 {
    let px = (pos.x * 0.5).round() as i32 as u32;
    let py = (pos.y * 0.5).round() as i32 as u32;
    let pz = (pos.z * 0.5).round() as i32 as u32;
    let s = mix_seed(fire_id, salt)
        ^ px.wrapping_mul(0x27D4_EB2D)
        ^ py.wrapping_mul(0x1656_67B1)
        ^ pz.wrapping_mul(0x9E37_79B9);
    hash01(s)
}

pub(super) fn hash01(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

pub(super) struct FireRng {
    state: u32,
}

impl FireRng {
    pub(super) fn new(seed: f32) -> Self {
        let bits = (seed.fract().abs() * 16_777_215.0) as u32;
        Self {
            state: bits.wrapping_add(0x9E37_79B9) | 1,
        }
    }

    // PF_BIAS_TYPE_STANDARD stores zero at the midpoint of its signed range.
    pub(super) fn biased(&mut self, amount: f32) -> f32 {
        let bias = 1.0_f32.midpoint(amount);
        let u = self.next();
        u / (1.0 + (1.0 / bias - 2.0) * (1.0 - u))
    }

    pub(super) fn next(&mut self) -> f32 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut t = self.state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 0x3D));
        ((t ^ (t >> 14)) as f32) / 4_294_967_296.0
    }
}
