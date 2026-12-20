use glam::{Mat4, Vec3, Vec4};

use crate::camera::{CameraMatrices, look_at_rh};

use super::{
    CLIP_TO_TEX_WGPU, MAX_SUN_CASCADES, SUN_CASCADE_0_SIZE, VIEWMODEL_SUN_LAYER,
    VIEWMODEL_SUN_ORIGIN, VIEWMODEL_SUN_SIZE,
};

pub(super) const SUN_DEFAULT_NEAR_RECEIVER_DISTANCE: f32 = 144.0;
pub(super) const SUN_DEFAULT_FAR_RECEIVER_DISTANCE: f32 = 700.0;
pub(super) const SUN_CASCADE_CROSSFADE: f32 = 32.0;
const SUN_SHADOW_REACH: f32 = 650.0;
const SUN_CASCADE_PADDING: f32 = 8.0;
const SUN_CASCADE_EXTENT_STEP: f32 = 32.0;
const SUN_CACHE_MARGIN: f32 = 0.125;
const SUN_XY_FADE: f32 = 0.035;
const SUN_DEPTH_FADE: f32 = 0.02;
const SUN_CAMERA_NEAR: f32 = 1.0;
const SUN_UP_POLE_THRESHOLD: f32 = 0.99;
/// Outermost cascade reach as a multiple of the far receiver distance (long CS2 sightlines).
const SUN_OUTER_CASCADE_EXTENSION: f32 = 2.5;

/// View-depth end of each sun cascade for `count` active cascades.
///
/// 1 = near only, 2 = near/far, 3 = near/far/outer, 4 = near/geometric-mid/far/outer.
/// Unused trailing entries repeat the last active split.
pub(super) fn sun_cascade_split_distances(
    near: f32,
    far: f32,
    camera_far: f32,
    count: usize,
) -> [f32; MAX_SUN_CASCADES] {
    let outer = (far * SUN_OUTER_CASCADE_EXTENSION).min(camera_far).max(far);
    let mid = (near * far).sqrt().clamp(near, far);
    match count {
        0 | 1 => [near; MAX_SUN_CASCADES],
        2 => [near, far, far, far],
        3 => [near, far, outer, outer],
        _ => [near, mid, far, outer],
    }
}

/// Right-handed orthographic projection mapping `[near, far]` along `-Z` into `wgpu`/Vulkan `[0, 1]` depth.
#[inline]
fn orthographic_rh(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let rml = 1.0 / (right - left);
    let tmb = 1.0 / (top - bottom);
    let fmn = 1.0 / (far - near);
    Mat4::from_cols(
        Vec4::new(2.0 * rml, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 * tmb, 0.0, 0.0),
        Vec4::new(0.0, 0.0, -fmn, 0.0),
        Vec4::new(
            -(right + left) * rml,
            -(top + bottom) * tmb,
            -near * fmn,
            1.0,
        ),
    )
}

/// Builds an orthonormal right-handed light basis `(right, up)` for unit `sun_dir` (pointing toward sun).
#[inline]
pub(super) fn build_light_basis(sun_dir: Vec3) -> (Vec3, Vec3) {
    let ref_up = if sun_dir.y.abs() > SUN_UP_POLE_THRESHOLD {
        Vec3::X
    } else {
        Vec3::Y
    };
    let right = ref_up.cross(sun_dir).normalize_or_zero();
    let up = sun_dir.cross(right).normalize_or_zero();
    (right, up)
}

// The hands and weapon share an eye-space palette. Keep the light frustum
// fixed around their grip, independent of the world FOV, crop and jitter.
const VIEWMODEL_SUN_SPAN: f32 = 56.0;
const VIEWMODEL_SUN_DEPTH: f32 = 112.0;

pub(super) fn viewmodel_sun_projection(camera: &CameraMatrices, sun_dir: Vec3) -> Mat4 {
    let sun_eye = camera.view.transform_vector3(sun_dir).normalize();
    let (_, up) = build_light_basis(sun_eye);
    let center = Vec3::new(0.0, 0.0, -20.0);
    let eye = center + sun_eye * (VIEWMODEL_SUN_DEPTH * 0.5 + SUN_CAMERA_NEAR);
    let r = VIEWMODEL_SUN_SPAN * 0.5;
    let proj = orthographic_rh(
        -r,
        r,
        -r,
        r,
        SUN_CAMERA_NEAR,
        SUN_CAMERA_NEAR + VIEWMODEL_SUN_DEPTH,
    );
    proj * look_at_rh(eye, center, up)
}

pub(super) fn viewmodel_sun_tile(visible: bool, active_cascades: usize) -> [f32; 4] {
    if !visible || active_cascades <= VIEWMODEL_SUN_LAYER {
        return [0.0; 4];
    }
    [
        VIEWMODEL_SUN_ORIGIN as f32 / SUN_CASCADE_0_SIZE as f32,
        VIEWMODEL_SUN_SIZE as f32 / SUN_CASCADE_0_SIZE as f32,
        VIEWMODEL_SUN_SPAN / VIEWMODEL_SUN_SIZE as f32 / VIEWMODEL_SUN_DEPTH,
        VIEWMODEL_SUN_LAYER as f32,
    ]
}

#[inline]
fn to_light_space(p: Vec3, right: Vec3, up: Vec3, sun_dir: Vec3) -> Vec3 {
    Vec3::new(p.dot(right), p.dot(up), p.dot(sun_dir))
}

#[inline]
pub(super) fn aabb_contains(
    outer_min: Vec3,
    outer_max: Vec3,
    inner_min: Vec3,
    inner_max: Vec3,
) -> bool {
    outer_min.x <= inner_min.x
        && outer_min.y <= inner_min.y
        && outer_min.z <= inner_min.z
        && inner_max.x <= outer_max.x
        && inner_max.y <= outer_max.y
        && inner_max.z <= outer_max.z
}

/// Fits the light-space AABB enclosing the camera frustum slice `[near, far]`.
pub(super) fn fit_receiver_bounds(
    camera: &CameraMatrices,
    near: f32,
    far: f32,
    right: Vec3,
    up: Vec3,
    sun_dir: Vec3,
) -> (Vec3, Vec3) {
    let inv_proj = camera.proj.inverse();
    let inv_view = camera.view.inverse();
    let safe_near = near.max(0.5);
    let safe_far = far.max(safe_near + 1.0);

    let mut min_pt = Vec3::splat(f32::INFINITY);
    let mut max_pt = Vec3::splat(f32::NEG_INFINITY);

    for ny in [-1.0_f32, 1.0] {
        for nx in [-1.0_f32, 1.0] {
            let corner_ray = inv_proj.project_point3(Vec3::new(nx, ny, 0.0));
            let ray_z = if corner_ray.z.abs() > 1e-6 {
                corner_ray.z
            } else {
                -safe_near
            };
            for dist in [safe_near, safe_far] {
                let view_pt = corner_ray * (-dist / ray_z);
                let world_pt = inv_view.transform_point3(view_pt);
                let light_pt = to_light_space(world_pt, right, up, sun_dir);
                min_pt = min_pt.min(light_pt);
                max_pt = max_pt.max(light_pt);
            }
        }
    }
    (min_pt, max_pt)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FittedCascade {
    pub(super) light_view_proj: Mat4,
    pub(super) shadow_matrix: Mat4,
    pub(super) texel_world: f32,
    pub(super) depth_range: f32,
    pub(super) cached_min: Vec3,
    pub(super) cached_max: Vec3,
}

/// Computes a texel-snapped orthographic cascade frustum and cached interior receiver bounds
/// matching `968dc392:playerSunShadows.ts:fitShadowCamera`.
pub(super) fn fit_texel_snapped_cascade(
    cascade_size: u32,
    recv_min: Vec3,
    recv_max: Vec3,
    right: Vec3,
    up: Vec3,
    sun_dir: Vec3,
) -> FittedCascade {
    let span = (recv_max.x - recv_min.x)
        .max(recv_max.y - recv_min.y)
        .max(1.0);
    let extent = ((span * (1.0 + 2.0 * SUN_CACHE_MARGIN) + 2.0 * SUN_CASCADE_PADDING)
        / SUN_CASCADE_EXTENT_STEP)
        .ceil()
        .max(1.0)
        * SUN_CASCADE_EXTENT_STEP;

    let texel = extent / cascade_size as f32;
    let cx = (f32::midpoint(recv_min.x, recv_max.x) / texel).round() * texel;
    let cy = (f32::midpoint(recv_min.y, recv_max.y) / texel).round() * texel;

    let depth_margin =
        SUN_CASCADE_PADDING + (recv_max.z - recv_min.z + SUN_SHADOW_REACH) * SUN_CACHE_MARGIN;
    let cz = recv_max.z + depth_margin + SUN_SHADOW_REACH;
    let near = SUN_CAMERA_NEAR;
    let far = (cz - recv_min.z + depth_margin).max(near + 16.0);
    let depth_range = far - near;

    let cam_world = right * cx + up * cy + sun_dir * cz;
    let view = look_at_rh(cam_world, cam_world - sun_dir, up);
    let half = extent * 0.5;
    let proj = orthographic_rh(-half, half, -half, half, near, far);
    let light_view_proj = proj * view;
    let shadow_matrix = CLIP_TO_TEX_WGPU * light_view_proj;

    // Keep cached receiver box inset from fade borders and preserve upstream shadow reach.
    let interior = extent * (0.5 - SUN_XY_FADE) - texel;
    let depth_inset = depth_range * SUN_DEPTH_FADE + texel;
    let cached_min = Vec3::new(cx - interior, cy - interior, cz - far + depth_inset);
    let cached_max = Vec3::new(
        cx + interior,
        cy + interior,
        cz - near - SUN_SHADOW_REACH.max(depth_inset),
    );

    FittedCascade {
        light_view_proj,
        shadow_matrix,
        texel_world: texel,
        depth_range,
        cached_min,
        cached_max,
    }
}
