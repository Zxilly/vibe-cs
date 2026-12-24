//! Round-persistent brass shell casings ejected from the weapon's eject attachment.

use glam::{Mat3, Quat, Vec3};
use vibe_cs_source_assets::{NativeCasingEvent, ParticleProfile};

use super::{
    CombatFxSystem,
    geometry::{hash01, profile_drag, profile_gravity_y, range_sample},
    spawn_weapon::weapon_frame_start,
    types::{CASING_GRAVITY, CasingPose, FireEvent, RigidBodyProp},
};
use crate::decals_gpu::WorldCollisionBvh;

/// Bounded ring of settled brass kept on the floor for the round (oldest casing evicted first).
pub const MAX_ROUND_CASINGS: usize = 160;

/// World-space eject origin and outward kick direction for a shot. Uses the held weapon's
/// `weapon_eject` / `shell_eject` attachment when present, else the breech offset behind the
/// muzzle.
#[must_use]
pub fn brass_eject_origin(ev: &FireEvent) -> (Vec3, Vec3) {
    let right = ev.muzzle_right;
    if let Some(port) = ev.eject {
        let m = port.transform;
        let axis = m.x_axis.truncate().normalize_or_zero();
        // The left Beretta ejects outwards on the opposite side.
        let right = if port.event.attachment == "shell_eject2" {
            -right
        } else {
            right
        };
        let kick = if axis.dot(right) > 0.2 { axis } else { right };
        return (m.w_axis.truncate(), kick);
    }
    let fwd = ev.muzzle_forward;
    let up = ev.muzzle_up;
    (
        ev.muzzle_pos_world - fwd * 14.0 + right * 2.2 + up * 1.0,
        right,
    )
}

fn casing_birth(
    emitter: Option<(NativeCasingEvent, &ParticleProfile)>,
    age_sec: f32,
    dt: f32,
    newly_emitted: bool,
    pov_frame_sec: f32,
) -> Option<(f32, f32)> {
    let delay = emitter.map_or(0., |(event, profile)| {
        event.start_sec + profile.birth_times.first().copied().unwrap_or(0.)
    });
    // The viewmodel advances its shoot animation once before presenting
    // the first frame. A frame-zero marker with a 40 ms delay crosses on
    // the second 30 Hz presentation. Bolt and pump markers start later.
    // World shots use the demo clock.
    let presentation = |age| weapon_frame_start(age, pov_frame_sec) + pov_frame_sec;
    // Both ends of the interval must agree at an exact frame boundary,
    // including when (age - dt) rounds down by one ULP on the next frame.
    let since_start = |age| {
        let elapsed = presentation(age) - delay;
        if elapsed.abs() <= 2. * f32::EPSILON {
            0.
        } else {
            elapsed
        }
    };
    let elapsed = since_start(age_sec);
    let crossing = delay > 0. && since_start(age_sec - dt) < 0.;
    (elapsed >= 0. && (newly_emitted || crossing)).then_some((delay, elapsed))
}

#[test]
fn bolt_marker_and_particle_delay_cross_once_per_shot_on_both_clocks() {
    let event = NativeCasingEvent {
        profile: "casingAwp",
        start_sec: 0.7,
        attachment: "shell_eject",
    };
    let profile: ParticleProfile = serde_json::from_value(serde_json::json!({
        "birth_times": [0.04], "fade_out_absolute": false
    }))
    .unwrap();
    let emitter = Some((event, &profile));
    for fps in [30., 60., 100., 144.] {
        let dt = 1. / fps;
        for frame in [0., dt] {
            let mut count = 0;
            for i in 0..fps as usize {
                let age = i as f32 * dt;
                let elapsed = age + frame - 0.74;
                let birth = casing_birth(emitter, age, dt, i == 0, frame);
                if let Some((delay, flight)) = birth {
                    assert!((delay - 0.74).abs() < 1e-6);
                    assert!((flight - elapsed).abs() < 1e-6 && flight < dt);
                    assert_eq!(casing_birth(emitter, age, 0., false, frame), None);
                    assert_eq!(casing_birth(emitter, age, 0., true, frame), birth);
                    count += 1;
                }
                assert_eq!(count, usize::from(elapsed >= -2. * f32::EPSILON));
            }
        }
    }
    // A seek from before the bolt cycle to after the release crosses the
    // same marker, even when the particle simulation caps its physics dt.
    let (_, flight) = casing_birth(emitter, 1., 0.7, false, 0.).unwrap();
    assert!((flight - 0.26).abs() < 1e-6);
}

#[test]
fn a_continuous_burst_releases_one_case_for_each_trigger() {
    let event = NativeCasingEvent {
        profile: "casing9mm",
        start_sec: 0.,
        attachment: "shell_eject",
    };
    let profile: ParticleProfile = serde_json::from_value(serde_json::json!({
        "birth_times": [0.04], "fade_out_absolute": false
    }))
    .unwrap();
    let dt = 1. / 30.;
    let mut counts = [0; 9];
    for n in 0..30 {
        for (i, count) in counts.iter_mut().enumerate() {
            let age = n as f32 * dt - i as f32 * 0.08;
            if (0.0..=0.25).contains(&age)
                && casing_birth(Some((event, &profile)), age, dt, age < dt, dt).is_some()
            {
                *count += 1;
            }
        }
    }
    assert_eq!(counts, [1; 9]);
}

// The casing graphs set only RotateVector's maximum axis (-Z).
// The default minimum is +Z. Axis and rate share one per-particle draw.
fn casing_spin([lo, hi]: [f32; 2], sample: f32) -> Vec3 {
    let axis = if sample < 0.5 { Vec3::Y } else { Vec3::NEG_Y };
    axis * (lo + (hi - lo) * sample).to_radians()
}

// RenderModels uses the rotating normal as the model's Source X axis.
// Its fixed perpendicular is defined in Source coordinates, here mapped
// to renderer (X, Z, -Y). A world-up cross would keep every case flat.
fn casing_rotation(normal: Vec3, yaw: f32) -> Quat {
    let guess = Vec3::new(
        normal.y + (1. - normal.y) * normal.z * normal.z,
        -normal.x,
        0.,
    );
    let side = (guess - normal * normal.dot(guess)).normalize_or(Vec3::X);
    let basis = Mat3::from_cols(normal, side, normal.cross(side));
    Quat::from_mat3(&basis) * Quat::from_rotation_z(yaw)
}

#[test]
fn casing_spin_uses_both_axes_and_rebuilds_local_yaw_after_turning() {
    let range = [3500., 4500.];
    assert_eq!(casing_spin(range, 0.25), Vec3::Y * 3750_f32.to_radians());
    assert_eq!(
        casing_spin(range, 0.75),
        Vec3::NEG_Y * 4250_f32.to_radians()
    );
    let quarter = std::f32::consts::FRAC_PI_2;
    for (normal, side) in [
        (Vec3::X, Vec3::NEG_Y),
        (Vec3::NEG_X, Vec3::Y),
        (Vec3::Z, Vec3::X),
    ] {
        assert!((casing_rotation(normal, 0.) * Vec3::X).abs_diff_eq(normal, 1e-6));
        let turned = casing_rotation(normal, quarter);
        assert!((turned * Vec3::X).abs_diff_eq(side, 1e-6));
        assert!((turned * Vec3::Z).abs_diff_eq(normal.cross(side), 1e-6));
    }
}

impl RigidBodyProp {
    pub(super) fn model_rotation(&self) -> Quat {
        let Some(casing) = self.casing else {
            return self.rot;
        };
        let mut normal = self.rot * Vec3::Y;
        // RemapSpeed and SetVec retain only Source Y when the case stops.
        if self.settled {
            normal = Vec3::Z * normal.z.signum();
        }
        casing_rotation(normal, casing.yaw)
    }
}

impl CombatFxSystem {
    /// Slide age at release and free flight since release. Both the socket
    /// pose and the camera translation must be sampled before the combat step.
    pub(crate) fn eject_timing(
        &self,
        event: NativeCasingEvent,
        shot_tick: f64,
        tick: f64,
        tick_rate: f64,
        newly_emitted: bool,
        frame_sec: f32,
    ) -> Option<(f32, f32)> {
        let profile = self.profiles.get(event.profile)?;
        let age_sec = ((tick - shot_tick) / tick_rate) as f32;
        let dt = ((tick - self.last_tick) / tick_rate) as f32;
        casing_birth(
            Some((event, profile)),
            age_sec,
            dt,
            newly_emitted,
            frame_sec,
        )
    }

    /// The particle emitter follows the moving slide until its start time.
    /// Emit once on crossing, and replay only the time since birth on a seek.
    pub(super) fn spawn_brass_casing(
        &mut self,
        ev: &FireEvent,
        dt: f32,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let emitter = ev.eject.and_then(|port| {
            self.profiles
                .get(port.event.profile)
                .map(|profile| (port.event, profile))
        });
        let profile = emitter.map(|(_, profile)| profile);
        if profile.is_none() && !self.profiles.is_empty() {
            return;
        }
        let frame = if ev.pov.is_some() && profile.is_some() {
            self.capture_frame_sec
        } else {
            0.
        };
        let Some((_, elapsed)) = casing_birth(emitter, ev.age_sec, dt, ev.newly_emitted, frame)
        else {
            return;
        };

        let (pos, kick) = brass_eject_origin(ev);
        let [low, high] = profile
            .and_then(|p| p.velocity)
            .unwrap_or([[62., -14., 48.], [96., -32., 74.]]);
        let sample = |i: usize, salt| range_sample(None, [low[i], high[i]], ev.seed ^ salt);
        let (forward, up) = ev.eject.map_or((ev.muzzle_forward, ev.muzzle_up), |port| {
            let attachment = port.transform;
            (
                attachment.y_axis.truncate().normalize_or_zero(),
                attachment.z_axis.truncate().normalize_or_zero(),
            )
        });
        let vel = kick * sample(0, 0x44) + forward * sample(1, 0x66) + up * sample(2, 0x55);
        let ang_vel = casing_spin(
            profile
                .and_then(|p| p.rotation_rate)
                .unwrap_or([900., 2100.]),
            hash01(ev.seed ^ 0x49),
        );
        // RotateVector advances only NormalAlignToCP's port -Y. The model
        // applies attribute 12 in the resulting frame at presentation.
        let yaw = range_sample(
            profile.and_then(|p| p.casing_yaw_degrees),
            [0., 360.],
            ev.seed ^ 0x0C,
        );
        let rot = Quat::from_rotation_arc(Vec3::Y, -forward);
        // The VMDL is already in world units. The viewmodel only supplies the
        // attachment, never a second scale or a replacement model pivot.
        let scale = range_sample(profile.and_then(|p| p.radius), [1.; 2], ev.seed)
            * profile.and_then(|p| p.radius_scale).unwrap_or(1.);
        let model = profile.and_then(|p| p.casing_model).unwrap_or(0);
        let mesh = &self.casing_meshes[model];
        let mut body = RigidBodyProp {
            pos,
            vel,
            rot,
            fixed_pose: None,
            ang_vel,
            gravity: profile_gravity_y(profile, CASING_GRAVITY),
            drag: profile_drag(profile, 0.),
            radius: mesh.radius * scale,
            scale: Vec3::splat(scale),
            age: 0.0,
            life: f32::INFINITY,
            bounces: 0,
            settled: false,
            color: [0.53, 0.46, 0.29, 1.],
            metalness: mesh
                .material
                .as_ref()
                .map_or(1., |(_, metalness)| *metalness),
            roughness: 0.34,
            casing: Some(CasingPose {
                model,
                yaw: yaw.to_radians(),
            }),
        };
        body.advance(elapsed, bvh);
        self.push_round_casing(body);
    }

    /// Pushes a brass casing into the bounded round ring, evicting the oldest casing when full.
    pub(super) fn push_round_casing(&mut self, casing: RigidBodyProp) {
        let brass = self
            .casings_and_mags
            .iter()
            .filter(|b| b.casing.is_some())
            .count();
        if brass >= MAX_ROUND_CASINGS
            && let Some(oldest) = self
                .casings_and_mags
                .iter()
                .position(|b| b.casing.is_some())
        {
            self.casings_and_mags.remove(oldest);
        }
        self.casings_and_mags.push(casing);
    }
}
