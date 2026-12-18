//! Source-space to renderer Y-up coordinate math and multi-mode camera rig.

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Converts a Source 2 point `(x, y, z)` (Z-up) into renderer right-handed Y-up `(x, z, -y)`.
#[inline]
pub fn source_to_world(p: [f32; 3]) -> Vec3 {
    Vec3::new(p[0], p[2], -p[1])
}

/// Converts a Source 2 direction into renderer Y-up space.
#[inline]
pub fn source_dir_to_world(d: [f32; 3]) -> Vec3 {
    Vec3::new(d[0], d[2], -d[1]).normalize_or_zero()
}

/// Converts Source 2 yaw/pitch (degrees) into a unit forward direction in renderer Y-up space.
#[inline]
pub fn source_angles_to_forward(yaw_deg: f32, pitch_deg: f32) -> Vec3 {
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let cp = pitch.cos();
    let src = [yaw.cos() * cp, yaw.sin() * cp, -pitch.sin()];
    source_dir_to_world(src)
}

/// Converts a Source 2 camera quaternion `[x, y, z, w]` into renderer Y-up `(forward, up)`
/// preserving full camera roll (matching `968dc392:sceneMath.ts:cameraView`).
#[inline]
pub fn source_quat_to_forward_up(quat: [f32; 4]) -> (Vec3, Vec3) {
    let [qx, qy, qz, qw] = quat;
    let fwd = source_dir_to_world([
        1.0 - 2.0 * (qy * qy + qz * qz),
        2.0 * (qx * qy + qz * qw),
        2.0 * (qx * qz - qy * qw),
    ]);
    let up = source_dir_to_world([
        2.0 * (qx * qz + qy * qw),
        2.0 * (qy * qz - qx * qw),
        1.0 - 2.0 * (qx * qx + qy * qy),
    ]);
    let safe_fwd = if fwd.length_squared() > 1e-6 {
        fwd
    } else {
        Vec3::NEG_Z
    };
    let safe_up = if up.length_squared() > 1e-6 {
        up
    } else {
        Vec3::Y
    };
    (safe_fwd, safe_up)
}

/// Converts CS2/HLAE horizontal FOV (referenced to a 4:3 aperture) into vertical FOV in degrees
/// (matching `968dc392:sceneMath.ts:verticalFov`).
#[inline]
pub fn source_horizontal_to_vertical_fov_deg(source_fov_deg: f32) -> f32 {
    let half = (source_fov_deg.clamp(10.0, 170.0) * 0.5).to_radians();
    (2.0 * (half.tan() * 0.75).atan()).to_degrees()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraMode {
    Free,
    Follow,
    Camera,
    Pov,
}

#[derive(Debug, Clone, Copy)]
pub struct EyeOverride {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_deg: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct CameraMatrices {
    pub view: Mat4,
    pub proj: Mat4,
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub fov_y_rad: f32,
}

/// Interactive camera rig supporting Free orbit/fly, Follow, POV, and authored camera tracks
/// with smooth damping and roll-preserving camera overrides.
#[derive(Debug, Clone)]
pub struct CameraRig {
    pub mode: CameraMode,
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub desired_target: Vec3,
    pub desired_yaw: f32,
    pub desired_pitch: f32,
    pub desired_distance: f32,
    pub fov_y_deg: f32,
    pub eye_override: Option<EyeOverride>,
    pub followed_player_id: Option<String>,
    pub last_follow_pos: Option<Vec3>,
    pub has_framed: bool,
    /// HE blast screen-shake `(pitch, yaw, roll)` radians applied on top of every view.
    pub blast_shake: Vec3,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            mode: CameraMode::Free,
            target: Vec3::ZERO,
            yaw: 0.65,
            pitch: 0.55,
            distance: 900.0,
            desired_target: Vec3::ZERO,
            desired_yaw: 0.65,
            desired_pitch: 0.55,
            desired_distance: 900.0,
            fov_y_deg: 55.0,
            eye_override: None,
            followed_player_id: None,
            last_follow_pos: None,
            has_framed: false,
            blast_shake: Vec3::ZERO,
        }
    }
}

/// Right-handed look-at view matrix (camera looks down -Z, Y is up).
pub fn look_at_rh(eye: Vec3, center: Vec3, up: Vec3) -> Mat4 {
    let f = (center - eye).normalize_or_zero();
    let s = f.cross(up).normalize_or_zero();
    let u = s.cross(f);
    Mat4::from_cols(
        glam::Vec4::new(s.x, u.x, -f.x, 0.0),
        glam::Vec4::new(s.y, u.y, -f.y, 0.0),
        glam::Vec4::new(s.z, u.z, -f.z, 0.0),
        glam::Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

/// Right-handed perspective projection mapping `[z_near, z_far]` to wgpu/Vulkan clip depth `[0, 1]`.
pub fn perspective_rh(fov_y_rad: f32, aspect: f32, z_near: f32, z_far: f32) -> Mat4 {
    let f = 1.0 / (fov_y_rad * 0.5).tan();
    let r = z_far / (z_near - z_far);
    Mat4::from_cols(
        glam::Vec4::new(f / aspect, 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, f, 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, r, -1.0),
        glam::Vec4::new(0.0, 0.0, r * z_near, 0.0),
    )
}

impl CameraRig {
    /// Immediately snaps current camera state to desired values (no damping lag).
    pub fn snap_to_desired(&mut self) {
        self.target = self.desired_target;
        self.yaw = self.desired_yaw;
        self.pitch = self.desired_pitch;
        self.distance = self.desired_distance;
    }

    /// Sets a target orbit view, optionally damping smoothly toward it.
    pub fn set_orbit_target(
        &mut self,
        target: Vec3,
        yaw: f32,
        pitch: f32,
        distance: f32,
        smooth: bool,
    ) {
        self.desired_target = target;
        // Shortest-arc unwrap for yaw so smooth transitions never spin the long way around.
        let delta_yaw = wrap_angle_rad(yaw - self.yaw);
        self.desired_yaw = self.yaw + delta_yaw;
        self.desired_pitch = pitch.clamp(-1.45, 1.48);
        self.desired_distance = distance.clamp(24.0, 30_000.0);
        if !smooth {
            self.snap_to_desired();
        }
        self.has_framed = true;
    }

    /// Frames a map's world-space bounding box.
    pub fn frame_bounds(&mut self, min: Vec3, max: Vec3) {
        let center = (min + max) * 0.5;
        let extent = (max - min).length().max(400.0);
        self.followed_player_id = None;
        self.last_follow_pos = None;
        self.set_orbit_target(
            center,
            0.65,
            0.55,
            (extent * 0.45).clamp(350.0, 2600.0),
            false,
        );
    }

    /// Resets view to a specific world-space target point with standard overview offset.
    pub fn reset_to_point(&mut self, target: Vec3, smooth: bool) {
        // Matches CAMERA_CONFIG.resetOffset = [650, 850, 650].
        let offset = Vec3::new(650.0, 850.0, 650.0);
        let dist = offset.length();
        let horiz = (offset.x * offset.x + offset.z * offset.z).sqrt();
        let pitch = offset.y.atan2(horiz);
        let yaw = offset.x.atan2(offset.z);
        self.followed_player_id = None;
        self.last_follow_pos = None;
        self.set_orbit_target(target, yaw, pitch, dist, smooth);
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.desired_yaw -= dx * 0.0055;
        self.desired_pitch = (self.desired_pitch + dy * 0.0055).clamp(-1.45, 1.48);
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        let scale = (self.desired_distance * 0.0014).max(0.5);
        let right = Vec3::new(self.desired_yaw.cos(), 0.0, -self.desired_yaw.sin());
        let forward_xz = Vec3::new(-self.desired_yaw.sin(), 0.0, -self.desired_yaw.cos());
        self.desired_target -= right * (dx * scale);
        self.desired_target += forward_xz * (dy * scale);
    }

    pub fn zoom(&mut self, delta: f32) {
        let factor = (1.0 + delta * 0.0012).clamp(0.75, 1.35);
        self.desired_distance = (self.desired_distance * factor).clamp(24.0, 30_000.0);
    }

    pub fn move_local(&mut self, forward: f32, right: f32, up: f32, dt: f32) {
        let speed = (self.desired_distance * 0.9).clamp(240.0, 1800.0) * dt;
        let look = Vec3::new(
            -self.desired_yaw.sin() * self.desired_pitch.cos(),
            -self.desired_pitch.sin(),
            -self.desired_yaw.cos() * self.desired_pitch.cos(),
        )
        .normalize_or_zero();
        let right_vec = look.cross(Vec3::Y).normalize_or_zero();
        self.desired_target +=
            look * (forward * speed) + right_vec * (right * speed) + Vec3::Y * (up * speed);
    }

    /// Advances exponential damping toward desired orbit/target parameters.
    /// Returns `true` when the camera moved noticeably during this step.
    pub fn step_damping(&mut self, dt_sec: f32) -> bool {
        if matches!(self.mode, CameraMode::Camera | CameraMode::Pov) {
            return false;
        }
        let alpha = 1.0 - (-dt_sec.clamp(0.001, 0.1) / 0.075).exp();
        let target_diff = (self.desired_target - self.target).length_squared();
        let yaw_diff = (self.desired_yaw - self.yaw).abs();
        let pitch_diff = (self.desired_pitch - self.pitch).abs();
        let dist_diff = (self.desired_distance - self.distance).abs();

        if target_diff < 1e-4 && yaw_diff < 1e-4 && pitch_diff < 1e-4 && dist_diff < 1e-2 {
            self.snap_to_desired();
            return false;
        }

        self.target = self.target.lerp(self.desired_target, alpha);
        self.yaw += (self.desired_yaw - self.yaw) * alpha;
        self.pitch += (self.desired_pitch - self.pitch) * alpha;
        self.distance += (self.desired_distance - self.distance) * alpha;
        true
    }

    pub fn matrices(&self, aspect: f32) -> CameraMatrices {
        let safe_aspect = aspect.max(0.05);
        let (eye, target, up, fov_deg) = if let Some(ov) = self.eye_override {
            (ov.eye, ov.target, ov.up, ov.fov_y_deg)
        } else {
            let offset = Vec3::new(
                self.yaw.sin() * self.pitch.cos(),
                self.pitch.sin(),
                self.yaw.cos() * self.pitch.cos(),
            ) * self.distance;
            (self.target + offset, self.target, Vec3::Y, self.fov_y_deg)
        };
        let (target, up) = apply_blast_shake(eye, target, up, self.blast_shake);
        let forward = (target - eye).normalize_or_zero();
        let view = look_at_rh(eye, target, up);
        // Source horizontal FOV was already constrained before conversion.
        // Orbit controls use a narrower range than an authored camera.
        let fov_y_rad = if self.eye_override.is_some() {
            fov_deg.clamp(5.0, 175.0)
        } else {
            fov_deg.clamp(10.0, 140.0)
        }
        .to_radians();
        let proj = perspective_rh(fov_y_rad, safe_aspect, 4.0, 24_000.0);
        CameraMatrices {
            view,
            proj,
            view_proj: proj * view,
            eye,
            forward,
            up,
            fov_y_rad,
        }
    }

    /// Computes a world-space picking ray `(origin, dir)` from normalized viewport coordinates `[0, 1]`.
    pub fn ray_from_uv(&self, u: f32, v: f32, aspect: f32) -> (Vec3, Vec3) {
        let mats = self.matrices(aspect);
        let inv = mats.view_proj.inverse();
        let ndc_x = u * 2.0 - 1.0;
        let ndc_y = 1.0 - v * 2.0;
        let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (near, (far - near).normalize_or_zero())
    }
}

fn wrap_angle_rad(mut angle: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let pi = std::f32::consts::PI;
    angle = (angle + pi).rem_euclid(tau) - pi;
    angle
}

/// Rotates the view target/up by the HE blast shake `(pitch, yaw, roll)` angles.
fn apply_blast_shake(eye: Vec3, target: Vec3, up: Vec3, shake: Vec3) -> (Vec3, Vec3) {
    if shake == Vec3::ZERO {
        return (target, up);
    }
    let fwd = (target - eye).normalize_or_zero();
    let right = fwd.cross(up).normalize_or_zero();
    if fwd == Vec3::ZERO || right == Vec3::ZERO {
        return (target, up);
    }
    let true_up = right.cross(fwd);
    let q = Quat::from_axis_angle(fwd, shake.z)
        * Quat::from_axis_angle(true_up, shake.y)
        * Quat::from_axis_angle(right, shake.x);
    (eye + q * (target - eye), q * up)
}
