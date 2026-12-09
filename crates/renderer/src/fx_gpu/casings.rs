//! Round-persistent brass shell casings ejected from the weapon's eject attachment.

use glam::{Quat, Vec3};

use super::{
    CombatFxSystem,
    types::{FireEvent, RigidBodyProp},
};
use super::geometry::hash01;

/// Bounded ring of settled brass kept on the floor for the round (oldest casing evicted first).
pub const MAX_ROUND_CASINGS: usize = 160;

/// World-space eject origin and outward kick direction for a shot. Uses the held weapon's
/// `weapon_eject` / `shell_eject` attachment when present, else the breech offset behind the
/// muzzle.
#[must_use]
pub fn brass_eject_origin(ev: &FireEvent) -> (Vec3, Vec3) {
    let right = ev.muzzle_right;
    if let Some(m) = ev.eject_attachment_world {
        let axis = m.x_axis.truncate().normalize_or_zero();
        // Attachment +X points out of the ejection port; keep the kick on the weapon's right.
        let kick = if axis.dot(right) > 0.2 { axis } else { right };
        return (m.w_axis.truncate(), kick);
    }
    let fwd = ev.muzzle_forward;
    let up = ev.muzzle_up;
    (ev.muzzle_pos_world - fwd * 14.0 + right * 2.2 + up * 1.0, right)
}

impl CombatFxSystem {
    /// Ejects one spinning brass casing that bounces off the map BVH, settles and then stays
    /// for the rest of the round (cleared by `reset()` on round change / backward seek).
    pub(super) fn spawn_brass_casing(&mut self, ev: &FireEvent) {
        let (eject_pos, kick) = brass_eject_origin(ev);
        let up = ev.muzzle_up;
        let fwd = ev.muzzle_forward;
        let eject_vel = kick * (62.0 + hash01(ev.seed ^ 0x44) * 34.0)
            + up * (48.0 + hash01(ev.seed ^ 0x55) * 26.0)
            - fwd * (14.0 + hash01(ev.seed ^ 0x66) * 18.0);
        let scale_mul = if ev.is_bolt_action || ev.is_sniper {
            1.28
        } else if ev.is_pistol {
            0.82
        } else {
            1.0
        };
        self.push_round_casing(RigidBodyProp {
            pos: eject_pos,
            vel: eject_vel,
            rot: Quat::from_euler(
                glam::EulerRot::XYZ,
                hash01(ev.seed) * std::f32::consts::TAU,
                hash01(ev.seed ^ 0x03) * std::f32::consts::TAU,
                0.0,
            ),
            ang_vel: Vec3::new(
                (hash01(ev.seed ^ 0x47) - 0.5) * 32.0,
                16.0 + hash01(ev.seed ^ 0x49) * 22.0,
                (hash01(ev.seed ^ 0x4F) - 0.5) * 28.0,
            ),
            radius: 1.2 * scale_mul,
            scale: Vec3::splat(scale_mul),
            age: 0.0,
            life: f32::INFINITY,
            bounces: 0,
            settled: false,
            color: [0.254_298, 0.204_679, 0.103_154, 1.0],
            metalness: 0.92,
            roughness: 114.0 / 255.0,
            is_mag: false,
        });
    }

    /// Pushes a brass casing into the bounded round ring, evicting the oldest casing when full.
    pub(super) fn push_round_casing(&mut self, casing: RigidBodyProp) {
        let brass = self.casings_and_mags.iter().filter(|b| !b.is_mag).count();
        if brass >= MAX_ROUND_CASINGS
            && let Some(oldest) = self.casings_and_mags.iter().position(|b| !b.is_mag)
        {
            self.casings_and_mags.remove(oldest);
        }
        self.casings_and_mags.push(casing);
    }
}
