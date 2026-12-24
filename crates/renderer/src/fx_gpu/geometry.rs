use glam::Vec3;
use vibe_cs_source_assets::{ParticleBias, ParticleProfile};

use super::{pipeline::FxMeshVertex, types::StaticMeshGpu};

/// Exact CS2 C4 accelerating red LED blink pulse in `[0.0, 1.0]`.
///
/// Matches CS2 client timing: starts at `plant + 1.0s`, skips final `1.0s`, and schedules each
/// beep after `max(0.15, 0.1 + 0.9 * time_left / timer_sec)`.
#[must_use]
pub fn c4_led_blink_pulse(planted_age_sec: f32, timer_sec: f32) -> f32 {
    if planted_age_sec < 1.0 || planted_age_sec >= timer_sec - 1.0 || timer_sec <= 2.0 {
        return 0.0;
    }
    let mut t = 1.0_f32;
    let mut last_beep = 1.0_f32;
    while t <= planted_age_sec {
        last_beep = t;
        let left = (timer_sec - t).max(0.0);
        let interval = (0.10 + 0.90 * (left / timer_sec)).max(0.15);
        t += interval;
    }
    let since = planted_age_sec - last_beep;
    if since < 0.0 || since > 0.32 {
        return 0.0;
    }
    1.0 - smoothstep(0.055, 0.32, since)
}

pub(super) fn range_sample(range: Option<[f32; 2]>, fallback: [f32; 2], seed: u32) -> f32 {
    let [lo, hi] = range.unwrap_or(fallback);
    lo + (hi - lo) * hash01(seed)
}

/// The direct operator bias is the value at half time. A signed number
/// provider parameter uses a different neutral point and is remapped below.
pub(super) fn particle_bias(x: f32, bias: f32) -> f32 {
    if bias <= 0. {
        return 0.;
    }
    if bias >= 1. {
        return 1.;
    }
    x / ((1. - x) * (bias.recip() - 2.) + 1.)
}

pub(super) fn biased_range([lo, hi]: [f32; 2], bias: Option<ParticleBias>, seed: u32) -> f32 {
    let t = hash01(seed);
    let fraction = match bias {
        Some(ParticleBias::Standard(p)) => particle_bias(t, f32::midpoint(p, 1.)),
        Some(ParticleBias::Exponential(p)) => {
            // Negative parameters cover exponents 1..20, positive ones 1..0.
            let exponent = 1. - p * if p < 0. { 19. } else { 1. };
            t.powf(exponent)
        }
        None => t,
    };
    lo + (hi - lo) * fraction
}

#[test]
fn particle_operators_and_random_providers_have_distinct_bias_domains() {
    assert_eq!(particle_bias(0.25, 0.5), 0.25);
    assert!((particle_bias(0.25, 0.8) - 4. / 7.).abs() < 1e-6);
    assert!((particle_bias(0.5, 0.85) - 0.85).abs() < 1e-6);
    for seed in 1..32 {
        let t = hash01(seed);
        let sample = |b| biased_range([0., 1.], Some(b), seed);
        assert_eq!(sample(ParticleBias::Standard(0.)), t);
        assert!((sample(ParticleBias::Standard(0.6)) - particle_bias(t, 0.8)).abs() < 1e-6);
        assert!((sample(ParticleBias::Exponential(-3. / 19.)) - t.powi(4)).abs() < 1e-6);
        assert!((sample(ParticleBias::Exponential(0.5)) - t.sqrt()).abs() < 1e-6);
        assert_eq!(
            biased_range([2., 9.], None, seed),
            range_sample(None, [2., 9.], seed)
        );
    }
}

/// VPCF Hermite knots store slope per unit input, not per segment.
pub(super) fn particle_curve(knots: &[[f32; 4]], x: f32) -> f32 {
    let Some(first) = knots.first() else {
        return 1.0;
    };
    if x <= first[0] {
        return first[1];
    }
    for pair in knots.windows(2) {
        let [x0, y0, _, out] = pair[0];
        let [x1, y1, incoming, _] = pair[1];
        if x <= x1 {
            let width = x1 - x0;
            let t = (x - x0) / width;
            let u = 1. - t;
            return y0 * (1. + 2. * t) * u * u
                + y1 * (1. + 2. * u) * t * t
                + width * t * u * (out * u - incoming * t);
        }
    }
    knots[knots.len() - 1][1]
}

/// Converts authored `.vpcf_c` 0..255 sRGB (or 0..1 linear) colors to linear RGB.
pub(super) fn vpcf_rgb_to_linear(raw: [f32; 3]) -> [f32; 3] {
    let is_byte = raw[0] > 1.5 || raw[1] > 1.5 || raw[2] > 1.5;
    std::array::from_fn(|c| {
        let v = if is_byte {
            (raw[c] / 255.0).clamp(0.0, 1.0)
        } else {
            raw[c].max(0.0)
        };
        if is_byte { v.powf(2.2) } else { v }
    })
}

/// Spritecard decodes RGB after packing the final vertex tint to bytes.
pub(super) fn sprite_color(raw: Vec3) -> Vec3 {
    Vec3::from_array(raw.to_array().map(|byte| {
        let x = byte.floor() / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }))
}

/// Samples linear HDR RGB from an authored CS2 `.vpcf_c` [`ParticleProfile`] (`m_ColorMin/Max`
/// or `m_ConstantColor`, `m_vecColorScale`, and `m_flOverbrightFactor`).
pub(super) fn profile_rgb(
    profile: Option<&ParticleProfile>,
    fallback: [f32; 3],
    seed: u32,
) -> [f32; 3] {
    let Some(p) = profile else {
        return fallback;
    };
    let Some([cmin, cmax]) = p.color else {
        return fallback;
    };
    let t = hash01(seed);
    let raw = std::array::from_fn(|i| cmin[i] + (cmax[i] - cmin[i]) * t);
    let mut rgb = vpcf_rgb_to_linear(raw);
    if let Some(tint) = p.render_tint {
        let lin_tint = vpcf_rgb_to_linear(tint);
        for i in 0..3 {
            rgb[i] *= lin_tint[i];
        }
    }
    let overbright = p.overbright.unwrap_or(1.0).clamp(0.5, 10.0);
    [
        rgb[0] * overbright,
        rgb[1] * overbright,
        rgb[2] * overbright,
    ]
}

/// Samples `(size_start, size_end)` from an authored CS2 `.vpcf_c` [`ParticleProfile`]
/// (`radius`, `m_flRadiusScale`, and `C_OP_InterpolateRadius` `growth`).
pub(super) fn profile_size_pair(
    profile: Option<&ParticleProfile>,
    fallback_radius: [f32; 2],
    fallback_end_mul: f32,
    seed: u32,
) -> (f32, f32) {
    let base = biased_range(
        profile.and_then(|p| p.radius).unwrap_or(fallback_radius),
        profile.and_then(|p| p.radius_bias),
        seed,
    ) * profile
        .and_then(|p| p.radius_scale)
        .unwrap_or(1.0)
        .clamp(0.25, 4.0);
    if let Some([s0, s1, _]) = profile.and_then(|p| p.growth) {
        ((base * s0).max(0.2), (base * s1).max(0.2))
    } else {
        (base.max(0.2), (base * fallback_end_mul).max(0.2))
    }
}

/// Extracts downward renderer-Y gravity from Source Z-up `C_OP_BasicMovement::m_Gravity`.
pub(super) fn profile_gravity_y(profile: Option<&ParticleProfile>, fallback: f32) -> f32 {
    profile.and_then(|p| p.gravity).map_or(fallback, |g| -g[2])
}

/// Extracts linear drag from `C_OP_BasicMovement::m_fDrag`.
pub(super) fn profile_drag(profile: Option<&ParticleProfile>, fallback: f32) -> f32 {
    profile
        .and_then(|p| p.drag)
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map_or(fallback, vpcf_drag)
}

/// Maps authored `C_OP_BasicMovement::m_fDrag` onto the renderer's per-second linear drag.
pub(super) fn vpcf_drag(d: f32) -> f32 {
    if d < 0.5 { d * 30.0 } else { d }
}

/// Samples `(color_rgb, radius, intensity)` from a `.vpcf_c` deferred/omni2 light profile.
pub(super) fn profile_light(
    profile: Option<&ParticleProfile>,
    fallback_rgb: [f32; 3],
    fallback_radius: f32,
    fallback_intensity: f32,
) -> ([f32; 3], f32, f32) {
    let Some(p) = profile else {
        return (fallback_rgb, fallback_radius, fallback_intensity);
    };
    let color = p
        .light_color
        .map(vpcf_rgb_to_linear)
        .or_else(|| p.color.map(|[c, _]| vpcf_rgb_to_linear(c)))
        .filter(|c| c[0] + c[1] + c[2] > 0.05)
        .unwrap_or(fallback_rgb);
    let radius = p
        .radius
        .map(|[a, b]| f32::midpoint(a, b) * p.light_radius_scale.unwrap_or(1.0))
        .filter(|r| *r >= 24.0 && *r <= 900.0)
        .unwrap_or(fallback_radius);
    let intensity = p
        .light_intensity
        .filter(|v| *v > 0.05 && *v <= 40.0)
        .unwrap_or(fallback_intensity);
    (color, radius, intensity)
}

pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn ortho_basis(n: Vec3) -> (Vec3, Vec3) {
    let up = if n.y.abs() < 0.92 { Vec3::Y } else { Vec3::X };
    let t = up.cross(n).normalize_or_zero();
    let b = n.cross(t).normalize_or_zero();
    (t, b)
}

pub(super) fn hash_bits(seed: u32) -> u32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^ (x >> 16)
}

pub(super) fn hash01(seed: u32) -> f32 {
    (hash_bits(seed) & 0x00FF_FFFF) as f32 / 16_777_215.0
}

/// Upload each VMAT once, even when multiple casing models reference it.
pub(super) fn build_casing_meshes(
    gpu: &crate::gpu::GpuContext,
    layout: &wgpu::BindGroupLayout,
    casings: &vibe_cs_source_assets::NativeCasings,
) -> Vec<StaticMeshGpu> {
    let upload = |tex, srgb| {
        crate::decals_gpu::upload_native_texture_2d(
            &gpu.device,
            &gpu.queue,
            tex,
            srgb,
            gpu.has_bc_compression,
        )
    };
    let materials: Vec<_> = casings
        .materials
        .iter()
        .map(|m| {
            let color = upload(&m.color, true)?;
            let normal = upload(&m.normal_roughness, false)?;
            let ao = upload(&m.occlusion, false)?;
            Some((
                super::pipeline::mesh_material(&gpu.device, layout, [&color, &normal, &ao]),
                m.metalness,
            ))
        })
        .collect();
    casings
        .models
        .iter()
        .map(|model| {
            let vertices: Vec<_> = model
                .positions
                .iter()
                .enumerate()
                .map(|(i, &pos)| FxMeshVertex {
                    pos,
                    normal: model.normals[i],
                    uv: model.uvs[i],
                    tangent: model.tangents[i],
                })
                .collect();
            upload_mesh(
                &gpu.device,
                &vertices,
                model.triangles.as_flattened(),
                materials[model.material].clone(),
            )
        })
        .collect()
}

pub(super) fn build_box_mesh(device: &wgpu::Device, half: Vec3) -> StaticMeshGpu {
    let [hx, hy, hz] = half.to_array();
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        (
            [0.0, 0.0, 1.0],
            [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]],
        ),
        (
            [0.0, 0.0, -1.0],
            [
                [hx, -hy, -hz],
                [-hx, -hy, -hz],
                [-hx, hy, -hz],
                [hx, hy, -hz],
            ],
        ),
        (
            [1.0, 0.0, 0.0],
            [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]],
        ),
        (
            [-1.0, 0.0, 0.0],
            [
                [-hx, -hy, -hz],
                [-hx, -hy, hz],
                [-hx, hy, hz],
                [-hx, hy, -hz],
            ],
        ),
        (
            [0.0, 1.0, 0.0],
            [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]],
        ),
        (
            [0.0, -1.0, 0.0],
            [
                [-hx, -hy, -hz],
                [hx, -hy, -hz],
                [hx, -hy, hz],
                [-hx, -hy, hz],
            ],
        ),
    ];
    let mut verts = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (n, corners) in faces {
        let base = verts.len() as u32;
        for p in corners {
            verts.push(FxMeshVertex {
                pos: p,
                normal: n,
                uv: [0.; 2],
                tangent: [0.; 4],
            });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    upload_mesh(device, &verts, &indices, None)
}

fn upload_mesh(
    device: &wgpu::Device,
    vertices: &[FxMeshVertex],
    indices: &[u32],
    material: Option<(wgpu::BindGroup, f32)>,
) -> StaticMeshGpu {
    use wgpu::util::DeviceExt;
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-mesh-vb"),
        contents: bytemuck::cast_slice(vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-mesh-ib"),
        contents: bytemuck::cast_slice(indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    StaticMeshGpu {
        vb,
        ib,
        index_count: indices.len() as u32,
        material,
        radius: vertices
            .iter()
            .map(|v| v.pos[1].hypot(v.pos[2]))
            .fold(0., f32::max),
        instances: Vec::new(),
    }
}
