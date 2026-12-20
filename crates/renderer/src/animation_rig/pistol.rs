//! Recorded AimCS for single pistols. The arms follow the authored weapon
//! anchors, independently of the fraction of the aim taken up by the spine.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::NativeBoneTransform;

use super::{
    layers::rotate_local_aim,
    math::{compose_skeleton, motion_to_mat4},
    pose_eval::Aim,
};

#[derive(Debug, Clone)]
pub(super) struct PistolBones {
    spine: [usize; 4],
    neck: usize,
    head: usize,
    pivot: usize,
    weapon: usize,
    tip: usize,
    end: usize,
}

impl PistolBones {
    pub(super) fn resolve(
        index: &HashMap<String, usize>,
        parents: &[Option<usize>],
    ) -> Option<Self> {
        let pivot = *index.get("wpnpivot")?;
        let weapon = *index.get("wpn")?;
        let spine = [
            *index.get("spine_0")?,
            *index.get("spine_1")?,
            *index.get("spine_2")?,
            *index.get("spine_3")?,
        ];
        if parents[weapon] != Some(pivot)
            || spine
                .windows(2)
                .any(|pair| parents[pair[1]] != Some(pair[0]))
        {
            return None;
        }
        Some(Self {
            spine,
            neck: *index.get("neck_0")?,
            head: *index.get("head_0")?,
            pivot,
            weapon,
            tip: *index.get("wpntip")?,
            end: *index.get("wpnend")?,
        })
    }

    pub(super) fn apply(
        &self,
        parents: &[Option<usize>],
        local: &mut [NativeBoneTransform],
        world: &mut Vec<Mat4>,
        aim: &Aim,
    ) {
        let pitch = aim.pitch / 90.0;
        let yaw = aim.yaw / 90.0;
        let turn = yaw * if yaw < 0.0 { 55.0 } else { 65.0 };
        let torso = pitch
            * if pitch < 0.0 {
                25.5 + 10.0 * aim.crouch
            } else {
                10.0
            };
        let head = pitch
            * if pitch < 0.0 {
                35.0 - 10.0 * aim.crouch
            } else {
                35.0
            };
        // Turn around model up, then pitch around each joint's local Z.
        for (bone, amount) in self.spine.into_iter().zip([0.1, 0.2, 0.3, 0.4]) {
            rotate_local_aim(
                parents,
                local,
                world,
                bone,
                Quat::from_rotation_z((turn * amount).to_radians()),
            );
        }
        for (bone, degrees) in self
            .spine
            .into_iter()
            .zip([0.125, 0.225, 0.25, 0.40].map(|w| w * torso))
            .chain([(self.neck, 0.35 * head), (self.head, 0.65 * head)])
        {
            let rotation = Quat::from_array(local[bone].rotation);
            local[bone].rotation = (rotation * Quat::from_rotation_z(degrees.to_radians()))
                .normalize()
                .to_array();
        }

        // AimCS first places the detached weapon pivot at the aimed upper
        // spine. The additional model-space pitch swings the gun from there.
        let base = parents[self.spine[0]].map_or(Mat4::IDENTITY, |parent| world[parent]);
        let spine = self
            .spine
            .into_iter()
            .fold(base, |m, i| m * motion_to_mat4(local[i]));
        let (_, follow, _) = (spine * world[self.pivot].inverse()).to_scale_rotation_translation();
        let point = |i: usize| world[i].w_axis.truncate();
        let pivot = point(self.pivot);
        let swing_pitch = pitch * if pitch < 0.0 { 40.0 } else { 55.0 };
        let swing = Quat::from_rotation_y(swing_pitch.to_radians()) * follow.normalize();
        let target = Quat::from_rotation_z(aim.yaw.to_radians())
            * Quat::from_rotation_y(aim.pitch.to_radians())
            * Vec3::X;
        let barrel = (point(self.tip) - point(self.end)).normalize_or(Vec3::X);
        let rotation = Quat::from_rotation_arc(swing * barrel, target) * swing;
        let stock = spine.w_axis.truncate() + swing * (point(self.end) - pivot + aim.offset);
        let correction =
            Mat4::from_rotation_translation(rotation, stock - rotation * point(self.end));
        // Keep both corrections when the ragdoll recomposes the local pose.
        let pivot_local = parents[self.pivot].map_or(spine, |p| world[p].inverse() * spine);
        let weapon_local = spine.inverse() * correction * world[self.weapon];
        for (i, transform) in [(self.pivot, pivot_local), (self.weapon, weapon_local)] {
            let (scale, rotation, translation) = transform.to_scale_rotation_translation();
            local[i].rotation = rotation.normalize().to_array();
            local[i].translation = translation.to_array();
            local[i].scale = scale.x;
        }
        *world = compose_skeleton(parents, local);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aimed_barrel_and_pivot_survive_recomposition_from_local_bones() {
        let names = [
            "spine_0", "spine_1", "spine_2", "spine_3", "neck_0", "head_0", "wpnpivot", "wpn",
            "wpntip", "wpnend",
        ];
        let index = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| (name.to_owned(), i))
            .collect();
        let parents = [
            None,
            Some(0),
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            None,
            Some(6),
            Some(7),
            Some(7),
        ];
        let bones = PistolBones::resolve(&index, &parents).unwrap();
        for (yaw, pitch) in [(-35.0, -30.0), (15.0, 50.0), (0.0, 0.0)] {
            let aim = Aim {
                yaw,
                pitch,
                crouch: 0.8,
                offset: Vec3::new(-3.0, 0.0, -4.0),
            };
            let mut local = [NativeBoneTransform::IDENTITY; 10];
            local[0].translation = [1.0, 0.0, 32.0];
            local[3].translation = [1.0, 0.0, 23.0];
            local[6].translation = [2.0, 0.0, 55.0];
            local[7].translation = [15.0, 0.0, 1.0];
            local[8].translation = [5.0, 0.0, 0.5];
            local[9].translation = [-2.0, 0.0, 0.0];
            let mut world = compose_skeleton(&parents, &local);
            bones.apply(&parents, &mut local, &mut world, &aim);
            assert!(world[6].abs_diff_eq(world[3], 1e-5));
            assert_eq!(world, compose_skeleton(&parents, &local));
            let barrel = (world[8].w_axis - world[9].w_axis).truncate().normalize();
            let target = Quat::from_rotation_z(yaw.to_radians())
                * Quat::from_rotation_y(pitch.to_radians())
                * Vec3::X;
            assert!(barrel.abs_diff_eq(target, 1e-5));
        }
    }
}
