//! Weapon charm pendulum swing solver with mount-plane clearance bisection.

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::NativeSkinnedModel;

use super::charm::{
    CHARM_BISECTION_STEPS, CHARM_LIMIT_RAD, CHARM_MIN_GRAVITY_Y, CHARM_MOUNT_CLEARANCE_EPS,
    CHARM_MOUNT_PLANE_MAX_DIST, CHARM_PROTECTED_RING_RADIUS,
};
use super::{CharmImpulseSample, charm_spring_response};
/// Pendulum swing solver with receiver mount-plane clearance for `vibe_charm_swing` accessories.
#[derive(Debug, Clone)]
pub struct CharmSwingSolver {
    pub bone_index: usize,
    pub parent_bone: Option<usize>,
    anchor: Vec3,
    rest_dir: Vec3,
    mount_plane: Option<(Vec3, f32)>,
    protected_vertices: Vec<Vec3>,
}

impl CharmSwingSolver {
    /// Builds a [`CharmSwingSolver`] from the weapon's charm bone and receiver triangles.
    #[must_use]
    pub fn from_model(
        model: &NativeSkinnedModel,
        bone_index: usize,
        inverse_binds: &[Mat4],
    ) -> Option<Self> {
        let inv = *inverse_binds.get(bone_index)?;
        let bind = inv.inverse();
        let parent_bone = model.bones.get(bone_index).and_then(|b| b.parent);
        // `evaluate_delta` is applied in parent-bone local space:
        // `*slot = parent_m * delta * (parent_m.inverse() * *slot)`.
        // Transform bind-space anchor, rest direction, receiver mount plane, and
        // protected charm vertices into parent-bone local space so the pendulum
        // pivots around the physical ring even when the parent bone is offset.
        let parent_inv_bind = parent_bone
            .and_then(|p| inverse_binds.get(p).copied())
            .unwrap_or(Mat4::IDENTITY);
        let local_bind = parent_inv_bind * bind;
        let anchor = local_bind.w_axis.truncate();
        let rest_dir = local_bind
            .transform_vector3(Vec3::NEG_Z)
            .normalize_or_zero();
        if rest_dir.length_squared() < 1e-6 {
            return None;
        }
        let bone_u8 = u8::try_from(bone_index).ok()?;

        let mut protected_vertices = Vec::new();
        let ring_sq = CHARM_PROTECTED_RING_RADIUS * CHARM_PROTECTED_RING_RADIUS;
        for (vi, pos) in model.positions.iter().enumerate() {
            if model.joints.get(vi).is_some_and(|j| j[0] == bone_u8) {
                let p = parent_inv_bind.transform_point3(Vec3::from_array(*pos));
                if p.distance_squared(anchor) > ring_sq {
                    protected_vertices.push(p);
                }
            }
        }

        // Locate nearest receiver triangle plane so the charm never clips inside the gun body.
        let mut nearest_sq = CHARM_MOUNT_PLANE_MAX_DIST * CHARM_MOUNT_PLANE_MAX_DIST;
        let mut mount_plane = None;
        for tri in model.indices.as_chunks::<3>().0 {
            let i0 = tri[0] as usize;
            if model.joints.get(i0).is_some_and(|j| j[0] == bone_u8) {
                continue;
            }
            let (Some(&p0), Some(&p1), Some(&p2)) = (
                model.positions.get(i0),
                model.positions.get(tri[1] as usize),
                model.positions.get(tri[2] as usize),
            ) else {
                continue;
            };
            let a = parent_inv_bind.transform_point3(Vec3::from_array(p0));
            let b = parent_inv_bind.transform_point3(Vec3::from_array(p1));
            let c = parent_inv_bind.transform_point3(Vec3::from_array(p2));
            let n = (b - a).cross(c - a);
            let n_len = n.length();
            if n_len < 1e-6 {
                continue;
            }
            let unit_n = n / n_len;
            let closest = closest_point_on_triangle(anchor, a, b, c);
            let d_sq = closest.distance_squared(anchor);
            if d_sq < nearest_sq {
                nearest_sq = d_sq;
                mount_plane = Some((unit_n, -unit_n.dot(closest)));
            }
        }

        Some(Self {
            bone_index,
            parent_bone,
            anchor,
            rest_dir,
            mount_plane,
            protected_vertices,
        })
    }

    /// Evaluates the local delta transform for the charm bone given world-space inertia and
    /// the weapon parent's world transform (`weapon_world * parent_bone_world`).
    #[must_use]
    pub fn evaluate_delta(&self, parent_to_world: Mat4, inertia_world: Vec3) -> Mat4 {
        let world_to_bind = parent_to_world.inverse();
        let mut gravity = inertia_world;
        gravity.y = (gravity.y - 1.0).min(CHARM_MIN_GRAVITY_Y);
        let desired = world_to_bind.transform_vector3(gravity).normalize_or_zero();
        if desired.length_squared() < 1e-6 {
            return Mat4::IDENTITY;
        }
        let mut swing = Quat::from_rotation_arc(self.rest_dir, desired);
        let angle = swing.angle_between(Quat::IDENTITY);
        if angle > CHARM_LIMIT_RAD {
            swing = Quat::IDENTITY.slerp(swing, CHARM_LIMIT_RAD / angle);
        }
        if let Some((plane_n, plane_d)) = self.mount_plane
            && !self.clears_mount(swing, plane_n, plane_d)
        {
            let mut lo = 0.0f32;
            let mut hi = 1.0f32;
            for _ in 0..CHARM_BISECTION_STEPS {
                let mid = f32::midpoint(lo, hi);
                if self.clears_mount(Quat::IDENTITY.slerp(swing, mid), plane_n, plane_d) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            swing = Quat::IDENTITY.slerp(swing, lo);
        }
        let rotated_anchor = swing * self.anchor;
        Mat4::from_rotation_translation(swing, self.anchor - rotated_anchor)
    }

    /// Accumulates world-space inertial acceleration from recent turn/accel/recoil impulses.
    #[must_use]
    pub fn accumulate_inertia(samples: &[CharmImpulseSample]) -> Vec3 {
        let mut out = Vec3::ZERO;
        for s in samples {
            out += s.impulse * charm_spring_response(s.age_sec);
        }
        out
    }

    fn clears_mount(&self, rot: Quat, plane_n: Vec3, plane_d: f32) -> bool {
        for &v in &self.protected_vertices {
            let bind_dist = plane_n.dot(v) + plane_d;
            let moved = rot * (v - self.anchor) + self.anchor;
            let moved_dist = plane_n.dot(moved) + plane_d;
            if moved_dist < bind_dist.min(0.0) - CHARM_MOUNT_CLEARANCE_EPS {
                return false;
            }
        }
        true
    }
}

fn closest_point_on_triangle(pt: Vec3, v0: Vec3, v1: Vec3, v2: Vec3) -> Vec3 {
    let ab = v1 - v0;
    let ac = v2 - v0;
    let ap = pt - v0;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return v0;
    }
    let bp = pt - v1;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return v1;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let bary_v = d1 / (d1 - d3);
        return v0 + ab * bary_v;
    }
    let cp = pt - v2;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return v2;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let bary_w = d2 / (d2 - d6);
        return v0 + ac * bary_w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let bary_w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return v1 + (v2 - v1) * bary_w;
    }
    let denom = 1.0 / (va + vb + vc).max(1e-8);
    let bary_v = vb * denom;
    let bary_w = vc * denom;
    v0 + ab * bary_v + ac * bary_w
}
