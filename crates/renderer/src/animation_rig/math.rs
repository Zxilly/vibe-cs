//! Pose accumulation, gait stride, clip timing/mixing, and skeleton/direction math helpers.

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{NativeBoneTransform, NativeDirection, NativePoseTrack};

use super::Vec4;
use super::rig::ClassClipSet;
pub(super) struct PoseAccum {
    t: Vec<[f32; 3]>,
    q: Vec<[f32; 4]>,
    s: Vec<f32>,
    pub(super) total_weight: f32,
}

impl PoseAccum {
    pub(super) fn new(bones: usize) -> Self {
        Self {
            t: vec![[0.0; 3]; bones],
            q: vec![[0.0; 4]; bones],
            s: vec![0.0; bones],
            total_weight: 0.0,
        }
    }

    pub(super) fn accumulate_frames(
        &mut self,
        frames: &[Vec<NativeBoneTransform>],
        phase: f32,
        weight: f32,
    ) {
        if frames.is_empty() || weight <= 1e-6 {
            return;
        }
        let max_f = frames.len() - 1;
        let f = phase.clamp(0.0, 1.0) * max_f as f32;
        let low = (f.floor() as usize).min(max_f);
        let high = (low + 1).min(max_f);
        let frac = if high == low {
            0.0
        } else {
            (f - low as f32).clamp(0.0, 1.0)
        };
        if frac == 0.0 {
            self.accumulate_slice(&frames[low], weight);
            return;
        }
        self.total_weight += weight;
        for (i, (&a, &b)) in frames[low]
            .iter()
            .zip(&frames[high])
            .take(self.t.len())
            .enumerate()
        {
            let rotation = Quat::from_array(a.rotation)
                .normalize()
                .slerp(Quat::from_array(b.rotation).normalize(), frac);
            self.accumulate_bone(
                i,
                NativeBoneTransform {
                    rotation: rotation.to_array(),
                    translation: std::array::from_fn(|axis| {
                        a.translation[axis] + (b.translation[axis] - a.translation[axis]) * frac
                    }),
                    scale: a.scale + (b.scale - a.scale) * frac,
                },
                weight,
            );
        }
    }

    pub(super) fn accumulate_slice(&mut self, frame: &[NativeBoneTransform], weight: f32) {
        if weight <= 1e-6 {
            return;
        }
        self.total_weight += weight;
        let n = self.t.len().min(frame.len());
        for (i, &m) in frame.iter().enumerate().take(n) {
            self.accumulate_bone(i, m, weight);
        }
    }

    fn accumulate_bone(&mut self, i: usize, bone: NativeBoneTransform, weight: f32) {
        for (sum, value) in self.t[i].iter_mut().zip(bone.translation) {
            *sum += value * weight;
        }
        let dot = Quat::from_array(self.q[i]).dot(Quat::from_array(bone.rotation));
        let signed = if dot < 0.0 { -weight } else { weight };
        for (sum, value) in self.q[i].iter_mut().zip(bone.rotation) {
            *sum += value * signed;
        }
        self.s[i] += bone.scale * weight;
    }

    pub(super) fn finalize(self) -> Vec<NativeBoneTransform> {
        self.finalize_pose(false)
    }

    pub(super) fn finalize_pose(self, additive: bool) -> Vec<NativeBoneTransform> {
        let inv_w = if self.total_weight > 1e-5 {
            1.0 / self.total_weight
        } else {
            1.0
        };
        let n = self.t.len();
        (0..n)
            .map(|i| {
                let q = self.q[i];
                let q_len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
                let rot = if q_len > 1e-6 {
                    [q[0] / q_len, q[1] / q_len, q[2] / q_len, q[3] / q_len]
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                };
                let raw_scale = self.s[i] * inv_w;
                NativeBoneTransform {
                    rotation: rot,
                    translation: [
                        self.t[i][0] * inv_w,
                        self.t[i][1] * inv_w,
                        self.t[i][2] * inv_w,
                    ],
                    scale: if additive {
                        raw_scale
                    } else {
                        raw_scale.max(1e-3)
                    },
                }
            })
            .collect()
    }
}

pub(super) fn running_weight(clips: &ClassClipSet, speed: f32) -> f32 {
    let (Some(walk), Some(run)) = (clips.walk_speed, clips.run_speed) else {
        return 1.0;
    };
    if run <= walk + 1e-3 {
        return 1.0;
    }
    smoothstep(walk, run, speed)
}

pub(super) fn gait_stride(clips: &ClassClipSet, speed: f32, duck: f32) -> f32 {
    let run_w = running_weight(clips, speed);
    let stand_stride = match (clips.walk_stride, clips.run_stride) {
        (Some(w), Some(r)) => w + (r - w) * run_w,
        (Some(w), None) => w,
        (None, Some(r)) => r,
        (None, None) => 110.0,
    };
    let crouch_stride = clips.crouch_stride.unwrap_or(stand_stride * 0.55);
    stand_stride + (crouch_stride - stand_stride) * duck
}

pub(super) fn find_secondary_track(
    track: &NativePoseTrack,
    rig_id: usize,
) -> Option<&NativePoseTrack> {
    if track.skeleton_id == rig_id {
        return Some(track);
    }
    for child in &track.secondary {
        if let Some(found) = find_secondary_track(child, rig_id) {
            return Some(found);
        }
    }
    None
}

pub(super) fn clip_phase(duration: f32, age: f32) -> f32 {
    if duration > 1e-5 {
        (age / duration).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(super) fn clip_mix(track: &NativePoseTrack, age: f32, remaining: f32, hold: bool) -> f32 {
    if track.fps <= 0.0 {
        return 1.0;
    }
    let enter = (age * track.fps).clamp(0.0, 1.0);
    if hold {
        enter
    } else {
        enter * ((track.duration - age).min(remaining) * track.fps).clamp(0.0, 1.0)
    }
}

pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Frame-rate-independent exponential damping toward `target`.
pub(super) fn damp_exp(current: f32, target: f32, rate_per_sec: f32, dt: f32) -> f32 {
    let alpha = 1.0 - (-rate_per_sec * dt.max(0.0)).exp();
    current + (target - current) * alpha
}

/// Short-window local-bone SLERP/LERP crossfade state for eliminating 1-frame stance/action pops.
#[derive(Debug, Clone, Default)]
pub struct PoseBlendState {
    from_local: Option<Vec<NativeBoneTransform>>,
    elapsed_sec: f32,
    duration_sec: f32,
}

impl PoseBlendState {
    pub(super) fn start(&mut self, from: Option<&[NativeBoneTransform]>, duration_sec: f32) {
        if let Some(pose) = from
            && !pose.is_empty()
            && duration_sec > 1e-3
        {
            self.from_local = Some(pose.to_vec());
            self.elapsed_sec = 0.0;
            self.duration_sec = duration_sec;
        }
    }

    pub(super) fn clear(&mut self) {
        self.from_local = None;
        self.elapsed_sec = 0.0;
        self.duration_sec = 0.0;
    }

    /// Blends `local` from the captured previous pose when a crossfade is active.
    /// Returns `true` if `local` was modified and world bones should be recomposed.
    pub(super) fn apply(&mut self, dt: f32, local: &mut [NativeBoneTransform]) -> bool {
        let Some(from) = self.from_local.as_deref() else {
            return false;
        };
        if from.len() != local.len() || self.duration_sec <= 1e-3 {
            self.clear();
            return false;
        }
        self.elapsed_sec += dt.max(0.0);
        let raw_t = self.elapsed_sec / self.duration_sec;
        if raw_t >= 1.0 {
            self.clear();
            return false;
        }
        let weight_to = smoothstep(0.0, 1.0, raw_t);
        for (dst, src) in local.iter_mut().zip(from) {
            let q0 = Quat::from_array(src.rotation).normalize();
            let mut q1 = Quat::from_array(dst.rotation).normalize();
            if q0.dot(q1) < 0.0 {
                q1 = -q1;
            }
            dst.rotation = q0.slerp(q1, weight_to).to_array();
            for axis in 0..3 {
                dst.translation[axis] =
                    src.translation[axis] + (dst.translation[axis] - src.translation[axis]) * weight_to;
            }
            dst.scale = src.scale + (dst.scale - src.scale) * weight_to;
        }
        true
    }
}

pub(super) fn update_action_and_blend(
    state: &mut super::PlayerAnimState,
    desired_action: Option<super::PlayerActionKind>,
    weapon_kind: Option<&super::WeaponActionKind>,
    alive: bool,
    tick: f64,
) {
    let (weapon_tag, weapon_blend_sec) = weapon_action_blend_tag(weapon_kind);
    if desired_action != state.active_action {
        if alive {
            let dur = match desired_action {
                Some(super::PlayerActionKind::Jump | super::PlayerActionKind::Land) => 0.09,
                _ => 0.14,
            };
            state.pose_blend.start(state.last_live_local.as_deref(), dur);
        } else {
            state.pose_blend.clear();
        }
        state.active_action = desired_action;
        state.action_start_tick = tick;
    } else if alive && weapon_tag != state.last_weapon_action_tag {
        state.pose_blend.start(state.last_live_local.as_deref(), weapon_blend_sec);
    }
    state.last_weapon_action_tag = weapon_tag;
}

fn weapon_action_blend_tag(kind: Option<&super::WeaponActionKind>) -> (u8, f32) {
    match kind {
        None => (0, 0.12),
        Some(super::WeaponActionKind::Fire | super::WeaponActionKind::DualFire { .. }) => (1, 0.07),
        Some(super::WeaponActionKind::Reload | super::WeaponActionKind::ReloadEmpty) => (2, 0.12),
        Some(super::WeaponActionKind::Deploy) => (3, 0.12),
        Some(super::WeaponActionKind::GrenadePullpin) => (4, 0.10),
        Some(super::WeaponActionKind::GrenadeThrow { .. }) => (5, 0.08),
        Some(super::WeaponActionKind::KnifeSlash { .. }) => (6, 0.07),
        Some(super::WeaponActionKind::Named(_)) => (7, 0.10),
    }
}

pub(super) fn wrap_deg(angle: f32) -> f32 {
    (angle + 180.0).rem_euclid(360.0) - 180.0
}

pub(super) fn angle_delta_deg(from: f32, to: f32) -> f32 {
    wrap_deg(to - from)
}

pub(super) fn motion_to_mat4(m: NativeBoneTransform) -> Mat4 {
    let q = Quat::from_array(m.rotation).normalize();
    let s = if m.scale.is_finite() && m.scale > 0.001 {
        m.scale
    } else {
        1.0
    };
    Mat4::from_scale_rotation_translation(Vec3::splat(s), q, Vec3::from_array(m.translation))
}

pub(super) fn compose_skeleton(
    parents: &[Option<usize>],
    local: &[NativeBoneTransform],
) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; local.len()];
    for i in 0..local.len() {
        let m = motion_to_mat4(local[i]);
        out[i] = parents[i].map_or(m, |p| out[p] * m);
    }
    out
}

pub(super) fn rows3x4_to_mat4(rows: [[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(rows[0][0], rows[1][0], rows[2][0], 0.0),
        Vec4::new(rows[0][1], rows[1][1], rows[2][1], 0.0),
        Vec4::new(rows[0][2], rows[1][2], rows[2][2], 0.0),
        Vec4::new(rows[0][3], rows[1][3], rows[2][3], 1.0),
    )
}

/// Computes the 8-way direction blend indices `(first, second, frac)` clockwise from `body_yaw_deg`.
#[must_use]
pub fn decompose_8way_direction(
    vx: f32,
    vy: f32,
    body_yaw_deg: f32,
) -> (NativeDirection, NativeDirection, f32) {
    let relative_rad = vy.atan2(vx) - body_yaw_deg.to_radians();
    let eighths = (-relative_rad / std::f32::consts::FRAC_PI_4).rem_euclid(8.0);
    let first = (eighths.floor() as usize) % 8;
    let second = (first + 1) % 8;
    let frac = eighths - eighths.floor();
    (
        NativeDirection::ALL[first],
        NativeDirection::ALL[second],
        frac,
    )
}

#[cfg(test)]
mod blend_tests {
    use super::*;

    #[test]
    fn pose_blend_and_duck_damping_smooth_transitions() {
        let d1 = damp_exp(0.0, 1.0, 14.0, 1.0 / 64.0);
        assert!(d1 > 0.15 && d1 < 0.30, "expected smooth single-tick duck step, got {d1}");
        let mut blend = PoseBlendState::default();
        let from = vec![NativeBoneTransform {
            translation: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
        }];
        let mut cur = vec![NativeBoneTransform {
            translation: [10.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
        }];
        blend.start(Some(&from), 0.12);
        assert!(blend.apply(0.06, &mut cur));
        assert!((cur[0].translation[0] - 5.0).abs() < 0.2);
        assert!(!blend.apply(0.08, &mut cur), "crossfade should complete cleanly");
    }
}
