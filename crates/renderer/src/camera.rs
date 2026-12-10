//! Source-space to renderer Y-up coordinate math and multi-mode camera rig.

use glam::{Mat4, Vec3};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraMode {
    Free,
    Follow,
    Camera,
}

#[derive(Debug, Clone, Copy)]
pub struct CameraMatrices {
    pub view: Mat4,
    pub proj: Mat4,
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub forward: Vec3,
    pub fov_y_rad: f32,
}

/// Interactive camera rig supporting Free orbit/fly, Follow, POV, and authored camera tracks.
#[derive(Debug, Clone)]
pub struct CameraRig {
    pub mode: CameraMode,
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub fov_y_deg: f32,
    pub eye_override: Option<(Vec3, Vec3, f32)>,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            mode: CameraMode::Free,
            target: Vec3::ZERO,
            yaw: 0.6,
            pitch: 0.45,
            distance: 900.0,
            fov_y_deg: 68.0,
            eye_override: None,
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
    /// Frames a map's world-space bounding box.
    pub fn frame_bounds(&mut self, min: Vec3, max: Vec3) {
        let center = (min + max) * 0.5;
        let extent = (max - min).length().max(400.0);
        self.target = center;
        self.distance = (extent * 0.45).clamp(350.0, 2600.0);
        self.pitch = 0.55;
        self.yaw = 0.65;
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * 0.0055;
        self.pitch = (self.pitch + dy * 0.0055).clamp(-1.45, 1.48);
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        let scale = (self.distance * 0.0014).max(0.5);
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        let forward_xz = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos());
        self.target -= right * (dx * scale);
        self.target += forward_xz * (dy * scale);
    }

    pub fn zoom(&mut self, delta: f32) {
        let factor = (1.0 + delta * 0.0012).clamp(0.75, 1.35);
        self.distance = (self.distance * factor).clamp(80.0, 6000.0);
    }

    pub fn move_local(&mut self, forward: f32, right: f32, up: f32, dt: f32) {
        let speed = (self.distance * 0.9).clamp(240.0, 1800.0) * dt;
        let look = Vec3::new(
            -self.yaw.sin() * self.pitch.cos(),
            -self.pitch.sin(),
            -self.yaw.cos() * self.pitch.cos(),
        )
        .normalize_or_zero();
        let right_vec = look.cross(Vec3::Y).normalize_or_zero();
        self.target +=
            look * (forward * speed) + right_vec * (right * speed) + Vec3::Y * (up * speed);
    }

    pub fn matrices(&self, aspect: f32) -> CameraMatrices {
        let safe_aspect = aspect.max(0.05);
        let (eye, target, fov_deg) = if let Some((eye, look_at, fov)) = self.eye_override {
            (eye, look_at, fov)
        } else {
            let offset = Vec3::new(
                self.yaw.sin() * self.pitch.cos(),
                self.pitch.sin(),
                self.yaw.cos() * self.pitch.cos(),
            ) * self.distance;
            (self.target + offset, self.target, self.fov_y_deg)
        };
        let forward = (target - eye).normalize_or_zero();
        let view = look_at_rh(eye, target, Vec3::Y);
        let fov_y_rad = fov_deg.clamp(15.0, 120.0).to_radians();
        let proj = perspective_rh(fov_y_rad, safe_aspect, 4.0, 24_000.0);
        CameraMatrices {
            view,
            proj,
            view_proj: proj * view,
            eye,
            forward,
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
