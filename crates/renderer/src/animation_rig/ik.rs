//! Analytic two-bone IK matching CS2 `CTwoBoneIKUpdateNode` usage: both hands stay pinned
//! to the held weapon after the aim matrix, and grounded legs are solved hip -> knee -> ankle so both
//! boots sit on slopes and stairs.
//!
//! All solves operate on model-space (Source Z-up) world bone matrices. Each joint rotation is carried
//! rigidly through the joint's full descendant subtree (twist bones, fingers, ball/toe) so the skin
//! never tears.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use super::{AnimRig, EvaluatedPlayerPose};

/// Largest pelvis drop toward the lower supporting foot (Source units).
pub(super) const FOOT_IK_MAX_PELVIS_DROP: f32 = 18.0;
/// Largest per-foot lift solved through the leg chain on the higher foot.
pub(super) const FOOT_IK_MAX_FOOT_LIFT: f32 = 18.0;
/// Ground hits further than this above/below the hull bottom are treated as misses.
pub const FOOT_IK_PROBE_RANGE: f32 = 18.0;

/// A resolved `upper -> lower -> end` limb chain plus the descendant sets each joint moves.
#[derive(Debug, Clone)]
pub struct LimbChain {
    pub upper: usize,
    pub lower: usize,
    pub end: usize,
    upper_subtree: Vec<usize>,
    lower_subtree: Vec<usize>,
    end_subtree: Vec<usize>,
    /// Model-space bend direction used when the animated chain is (nearly) straight.
    pole_hint: Vec3,
}

impl LimbChain {
    /// Resolves `[upper, lower, end]` bone names, requiring a strict parent chain.
    #[must_use]
    pub fn resolve(
        bone_index: &HashMap<String, usize>,
        parents: &[Option<usize>],
        names: [&str; 3],
        pole_hint: Vec3,
    ) -> Option<Self> {
        let upper = *bone_index.get(names[0])?;
        let lower = *bone_index.get(names[1])?;
        let end = *bone_index.get(names[2])?;
        if !is_descendant(parents, lower, upper) || !is_descendant(parents, end, lower) {
            return None;
        }
        Some(Self {
            upper,
            lower,
            end,
            upper_subtree: subtree(parents, upper),
            lower_subtree: subtree(parents, lower),
            end_subtree: subtree(parents, end),
            pole_hint: pole_hint.normalize_or(Vec3::X),
        })
    }
}

fn is_descendant(parents: &[Option<usize>], bone: usize, ancestor: usize) -> bool {
    let mut cur = parents.get(bone).copied().flatten();
    while let Some(p) = cur {
        if p == ancestor {
            return true;
        }
        cur = parents.get(p).copied().flatten();
    }
    false
}

fn subtree(parents: &[Option<usize>], root: usize) -> Vec<usize> {
    (0..parents.len())
        .filter(|&i| i == root || is_descendant(parents, i, root))
        .collect()
}

/// Solves the analytic two-bone triangle for joints `a` (root), `b` (mid), `c` (end).
///
/// Returns the new `(mid, end)` positions. Bone lengths are preserved; the reach is clamped just
/// inside full extension (and outside full fold) so the chain never snaps or inverts, and the mid
/// joint bends toward `pole` within the plane spanned by the target direction.
#[must_use]
pub fn solve_two_bone(a: Vec3, b: Vec3, c: Vec3, target: Vec3, pole: Vec3) -> (Vec3, Vec3) {
    let l1 = (b - a).length();
    let l2 = (c - b).length();
    let to_target = target - a;
    let dist = to_target.length();
    let dir = if dist > 1e-5 {
        to_target / dist
    } else {
        (c - a).normalize_or(Vec3::X)
    };
    let max_reach = (l1 + l2) * 0.9999;
    let min_reach = ((l1 - l2).abs() * 1.0001).min(max_reach);
    let reach = dist.clamp(min_reach, max_reach);

    let along = if reach > 1e-5 {
        (l1 * l1 - l2 * l2 + reach * reach) / (2.0 * reach)
    } else {
        0.0
    };
    let height = (l1 * l1 - along * along).max(0.0).sqrt();
    let bend_raw = pole - a;
    let bend = (bend_raw - dir * bend_raw.dot(dir)).normalize_or(dir.any_orthonormal_vector());
    (a + dir * along + bend * height, a + dir * reach)
}

fn rotate_subtree(world: &mut [Mat4], bones: &[usize], pivot: Vec3, rotation: Quat) {
    let m =
        Mat4::from_translation(pivot) * Mat4::from_quat(rotation) * Mat4::from_translation(-pivot);
    for &i in bones {
        if let Some(w) = world.get_mut(i) {
            *w = m * *w;
        }
    }
}

fn arc(from: Vec3, to: Vec3) -> Option<Quat> {
    let f = from.try_normalize()?;
    let t = to.try_normalize()?;
    Some(Quat::from_rotation_arc(f, t))
}

/// Applies a two-bone solve to `world` so `chain.end` reaches `target`, optionally forcing the end
/// bone's world orientation. The pole comes from the animated mid joint, falling back to the
/// chain's anatomical hint when the limb is straight. Returns `false` for degenerate chains.
pub fn apply_two_bone_ik(
    world: &mut [Mat4],
    chain: &LimbChain,
    target: Vec3,
    end_rotation: Option<Quat>,
) -> bool {
    let pos = |w: &[Mat4], i: usize| w[i].w_axis.truncate();
    let (a, b, c) = (
        pos(world, chain.upper),
        pos(world, chain.lower),
        pos(world, chain.end),
    );
    let upper_len = (b - a).length();
    if upper_len < 1e-4 || (c - b).length() < 1e-4 {
        return false;
    }
    let axis = (c - a).normalize_or(Vec3::X);
    let offset = (b - a) - axis * (b - a).dot(axis);
    // Keep the elbow/knee plane attached to the limb as it swings. Using
    // the old mid-joint position as a fixed pole rolls the forearm upward
    // when AimCS retracts the weapon.
    let pole = if offset.length() > upper_len * 0.05 {
        a + arc(c - a, target - a).unwrap_or(Quat::IDENTITY) * offset
    } else {
        a + chain.pole_hint * upper_len
    };
    let (new_b, new_c) = solve_two_bone(a, b, c, target, pole);

    if let Some(r1) = arc(b - a, new_b - a) {
        rotate_subtree(world, &chain.upper_subtree, a, r1);
    }
    let (b1, c1) = (pos(world, chain.lower), pos(world, chain.end));
    if let Some(r2) = arc(c1 - b1, new_c - b1) {
        rotate_subtree(world, &chain.lower_subtree, b1, r2);
    }
    if let Some(goal) = end_rotation {
        let current = Quat::from_mat4(&world[chain.end]).normalize();
        let delta = (goal.normalize() * current.inverse()).normalize();
        rotate_subtree(world, &chain.end_subtree, pos(world, chain.end), delta);
    }
    true
}

/// Preserve each palm's authored offset from its weapon anchor. An action
/// such as a reload may release the support hand independently.
pub(super) struct Grip<'a> {
    arm: &'a LimbChain,
    anchor: usize,
    relative: Mat4,
}

impl<'a> Grip<'a> {
    pub(super) fn capture(
        rig: &'a AnimRig,
        world: &[Mat4],
        enabled: [bool; 2],
        snap_to_palms: bool,
    ) -> [Option<Self>; 2] {
        std::array::from_fn(|side| {
            if !enabled[side] {
                return None;
            }
            let arm = rig.arms[side].as_ref()?;
            let anchor = rig.grip_anchors[side]?;
            Some(Self {
                arm,
                anchor,
                relative: if snap_to_palms {
                    Mat4::IDENTITY
                } else {
                    world[anchor].inverse() * world[arm.end]
                },
            })
        })
    }

    /// Return the joints whose local rotations changed in the model-space solve.
    pub(super) fn solve(self, world: &mut [Mat4]) -> [usize; 3] {
        let target = world[self.anchor] * self.relative;
        let (_, rotation, translation) = target.to_scale_rotation_translation();
        apply_two_bone_ik(world, self.arm, translation, Some(rotation));
        [self.arm.upper, self.arm.lower, self.arm.end]
    }
}

/// Plants both feet on the visual floor.
///
/// `ground_height(column)` returns the renderer-world floor height under a world-space column
/// position (or `None` on a miss). `hull_floor_y` is the renderer-world Y of `m_vecOrigin` (hull
/// bottom). `view_step` is the recorded eye height relative to the normal height for this stance.
/// The pelvis follows the lower supporting foot, lifting the other foot through its leg chain.
///
/// Returns the pelvis offset applied to `pose.player_world` (renderer-world Y == Source Z) so the
/// ragdoll handoff can launch from the height the last live frame was actually rendered at.
pub fn plant_feet_on_ground(
    rig: &AnimRig,
    pose: &mut EvaluatedPlayerPose,
    hull_floor_y: f32,
    view_step: f32,
    ground_height: impl Fn(Vec3) -> Option<f32>,
) -> f32 {
    plant_feet(
        &rig.legs,
        &mut pose.world_bones,
        &mut pose.player_world,
        hull_floor_y,
        view_step,
        ground_height,
    )
}

/// Rig-independent core of [`plant_feet_on_ground`] over `[left, right]` leg chains.
pub(super) fn plant_feet(
    legs: &[Option<LimbChain>; 2],
    world_bones: &mut [Mat4],
    player_world: &mut Mat4,
    hull_floor_y: f32,
    view_step: f32,
    ground_height: impl Fn(Vec3) -> Option<f32>,
) -> f32 {
    let mut offsets = [None::<f32>; 2];
    for (slot, leg) in legs.iter().enumerate() {
        let Some(leg) = leg else { continue };
        let Some(ankle) = world_bones.get(leg.end) else {
            continue;
        };
        let ankle_w = player_world.transform_point3(ankle.w_axis.truncate());
        let column = Vec3::new(ankle_w.x, hull_floor_y, ankle_w.z);
        let offset = ground_height(column)
            .map(|g| g - hull_floor_y)
            .filter(|d| d.abs() <= FOOT_IK_PROBE_RANGE)
            .unwrap_or(0.0);
        offsets[slot] = Some(offset);
    }
    let Some(lowest) = offsets.iter().flatten().copied().reduce(f32::min) else {
        return 0.0;
    };
    // The recorded origin is on the physics hull. A flat visual floor can
    // sit below or above it (e.g. the tiles outside Tabaccheria on Inferno).
    let highest = offsets.iter().flatten().copied().fold(lowest, f32::max);
    let slope_drop = lowest - 0.0_f32.clamp(lowest, highest);
    // When the hull steps up before either boot, m_vecViewOffset.z records
    // the remaining vertical lag. Count the slope drop only once and never
    // lower the player past the supporting floor, even during a fast duck.
    let pelvis = slope_drop
        .min(view_step.max(lowest))
        .max(-FOOT_IK_MAX_PELVIS_DROP);
    player_world.w_axis.y += pelvis;

    let to_model = player_world.inverse();
    for (slot, leg) in legs.iter().enumerate() {
        let (Some(leg), Some(offset)) = (leg, offsets[slot]) else {
            continue;
        };
        let lift = (offset - lowest).min(FOOT_IK_MAX_FOOT_LIFT);
        if lift < 0.05 {
            continue;
        }
        let ankle = world_bones[leg.end];
        let target = ankle.w_axis.truncate() + to_model.transform_vector3(Vec3::Y * lift);
        let (_, rotation, _) = ankle.to_scale_rotation_translation();
        apply_two_bone_ik(world_bones, leg, target, Some(rotation));
    }
    pelvis
}
