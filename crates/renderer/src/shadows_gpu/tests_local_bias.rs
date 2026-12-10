//! CPU mirror tests for the capped local (spot/omni) shadow depth bias in `shadow_sample.wgsl`.
//!
//! The reference `playerLocalShadows.ts` bias (`0.0015` in post-projective depth) is equivalent to
//! roughly `0.0015 * w^2 / k` world units, which reaches 15-40u near the end of a lamp's range and
//! detaches contact shadows from feet. The shader caps it to a few light-space texels.

use glam::{Mat4, Vec3, Vec4};

use super::{CLIP_TO_TEX_WGPU, LOCAL_SHADOW_TILE_SIZE, SHADOW_SAMPLE_WGSL};
use crate::camera::{look_at_rh, perspective_rh};

const NDC_BIAS: f32 = 0.0015;
const DEPTH_BIAS_TEXELS: f32 = 2.0;
const MIN_DEPTH_BIAS: f32 = 0.5;
const TILE_PX: f32 = 512.0;
const NEAR: f32 = 10.0;
const FAR: f32 = 500.0;
const FOV_DEG: f32 = 95.0;

/// Mirror of `local_shadow_texel_world` in `shadow_sample.wgsl`.
fn texel_world(m: Mat4, w: f32, tile_px: f32) -> f32 {
    let row0 = m.row(0).truncate();
    let row3 = m.row(3).truncate();
    let half_f = (row0 - 0.5 * row3).length().max(1e-4);
    w / (half_f * tile_px.max(1.0))
}

/// Mirror of `local_shadow_reference_depth` in `shadow_sample.wgsl`.
fn reference_depth(m: Mat4, clip: Vec4, texel_bias_world: f32) -> f32 {
    let row2 = m.row(2).truncate();
    let row3 = m.row(3).truncate();
    let s = row2.dot(row3) / row3.length_squared().max(1e-8);
    let k = s * clip.w - clip.z;
    let ndc = clip.z / clip.w;
    let max_bias_world = texel_bias_world.max(MIN_DEPTH_BIAS);
    let capped = s - k / (clip.w - max_bias_world).max(1e-3);
    (ndc - NDC_BIAS).max(capped)
}

/// Same construction as `select_local_shadow_lights` (`CLIP_TO_TEX * perspective_rh * look_at_rh`).
fn light() -> (Mat4, Vec3, Vec3) {
    let eye = Vec3::new(100.0, 300.0, -50.0);
    let dir = Vec3::new(0.3, -1.0, 0.2).normalize();
    let view = look_at_rh(eye, eye + dir, Vec3::Y);
    let proj = perspective_rh(FOV_DEG.to_radians(), 1.0, NEAR, FAR);
    (CLIP_TO_TEX_WGPU * proj * view, eye, dir)
}

fn linear_depth(ndc: f32) -> f32 {
    NEAR * FAR / (FAR - ndc * (FAR - NEAR))
}

#[test]
fn local_bias_recovers_perspective_depth_terms_from_shadow_matrix() {
    let (m, eye, dir) = light();
    let clip = m * (eye + dir * 250.0).extend(1.0);
    assert!(
        (clip.w - 250.0).abs() < 1e-2,
        "clip.w must be light-view depth, got {}",
        clip.w
    );
    let row2 = m.row(2).truncate();
    let row3 = m.row(3).truncate();
    let s = row2.dot(row3) / row3.length_squared();
    let k = s * clip.w - clip.z;
    assert!((s - FAR / (FAR - NEAR)).abs() < 1e-4, "s = {s}");
    assert!((k - FAR * NEAR / (FAR - NEAR)).abs() < 1e-2, "k = {k}");
}

#[test]
fn local_bias_texel_world_matches_projected_footprint() {
    assert_eq!(LOCAL_SHADOW_TILE_SIZE, 512);
    let (m, eye, dir) = light();
    let right = dir.cross(Vec3::Y).normalize();
    for w in [20.0_f32, 120.0, 400.0] {
        let p = eye + dir * w;
        let texel = texel_world(m, w, TILE_PX);
        let expected = 2.0 * w * (FOV_DEG.to_radians() * 0.5).tan() / TILE_PX;
        assert!(
            (texel - expected).abs() <= expected * 1e-3,
            "w={w}: {texel} vs {expected}"
        );
        let a = m * p.extend(1.0);
        let b = m * (p + right * texel).extend(1.0);
        let du = (b.x / b.w - a.x / a.w).abs() * TILE_PX;
        assert!(
            (du - 1.0).abs() < 1e-2,
            "one texel_world must span one tile texel, got {du}"
        );
    }
}

#[test]
fn local_bias_keeps_reference_bias_near_the_light() {
    let (m, eye, dir) = light();
    for w in [12.0_f32, 20.0, 40.0] {
        let clip = m * (eye + dir * w).extend(1.0);
        let biased = reference_depth(m, clip, DEPTH_BIAS_TEXELS * texel_world(m, w, TILE_PX));
        let legacy = clip.z / clip.w - NDC_BIAS;
        assert!(
            (biased - legacy).abs() < 1e-7,
            "w={w}: {biased} vs {legacy}"
        );
    }
}

#[test]
fn local_bias_world_equivalent_stays_within_texel_cap_at_range() {
    let (m, eye, dir) = light();
    let clip = m * (eye + dir * 400.0).extend(1.0);
    let legacy_world = 400.0 - linear_depth(clip.z / clip.w - NDC_BIAS);
    assert!(
        legacy_world > 10.0,
        "legacy bias should be large at range: {legacy_world}"
    );

    for w in [100.0_f32, 200.0, 300.0, 400.0, 480.0] {
        let clip = m * (eye + dir * w).extend(1.0);
        let texel = texel_world(m, w, TILE_PX);
        let cap = (DEPTH_BIAS_TEXELS * texel).max(MIN_DEPTH_BIAS);
        let ref_depth = reference_depth(m, clip, DEPTH_BIAS_TEXELS * texel);
        let bias_world = w - linear_depth(ref_depth);
        assert!(
            bias_world > 0.0,
            "w={w}: bias must still push toward the light"
        );
        assert!(
            bias_world <= cap + 0.05,
            "w={w}: bias {bias_world}u exceeds cap {cap}u"
        );
    }
}

#[test]
fn shader_local_bias_constants_match_cpu_mirror() {
    for needle in [
        "fn local_shadow_reference_depth(",
        "fn local_shadow_texel_world(",
        "const LOCAL_SHADOW_NDC_BIAS: f32 = 0.0015;",
        "const LOCAL_SHADOW_DEPTH_BIAS_TEXELS: f32 = 2.0;",
        "const LOCAL_SHADOW_MIN_DEPTH_BIAS: f32 = 0.5;",
    ] {
        assert!(SHADOW_SAMPLE_WGSL.contains(needle), "missing `{needle}`");
    }
    assert!(
        !SHADOW_SAMPLE_WGSL.contains("uvz.z - 0.0015"),
        "uncapped NDC bias reintroduced"
    );
}

/// Sun CSM/PCSS seam contract. VRF `common/lighting.slang:144-147` layers the sun shadow map on top of the
/// baked visibility, so dynamic penumbrae must stay contact-hard (physical 0.53 deg sun) to meet baked edges.
#[test]
fn sun_pcss_penumbra_stays_contact_hard_with_physical_sun_angle() {
    use super::frustum::SUN_DEFAULT_ANGULAR_DIAMETER_DEG;
    use super::uniforms::SUN_PCSS_DEFAULT;
    // tan(0.53 deg / 2): a 40u crate widens its penumbra by only ~0.19u at the far shadow edge.
    let slope = (SUN_DEFAULT_ANGULAR_DIAMETER_DEG.to_radians() * 0.5).tan();
    assert!((40.0 * slope - 0.185).abs() < 0.01);
    let [min_kernel, max_kernel, slope_bias, normal_offset] = SUN_PCSS_DEFAULT;
    assert!(
        (0.5..1.0).contains(&min_kernel),
        "contact edge must stay ~1 texel"
    );
    assert!(max_kernel <= 8.0 && slope_bias > 0.0 && normal_offset < 1.0);
    assert!(SHADOW_SAMPLE_WGSL.contains(
        "radius = clamp(receiver_to_blocker * shadow_u.sun_dir_penumbra.w, min_kernel, max_kernel);"
    ));
    assert!(SHADOW_SAMPLE_WGSL.contains("var lit = min(dynamic_lit, static_lit);"));
}
