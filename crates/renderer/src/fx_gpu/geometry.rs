use glam::Vec3;
use vibe_cs_source_assets::ParticleProfile;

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
    let base = range_sample(profile.and_then(|p| p.radius), fallback_radius, seed)
        * profile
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

pub(super) fn hash01(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

pub(super) fn build_cylinder_mesh(
    device: &wgpu::Device,
    sides: u32,
    r_bottom: f32,
    r_top: f32,
    height: f32,
) -> StaticMeshGpu {
    use wgpu::util::DeviceExt;
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    let half_h = height * 0.5;
    for i in 0..sides {
        let a = (i as f32 / sides as f32) * std::f32::consts::TAU;
        let (s, c) = a.sin_cos();
        let n = [c, 0.0, s];
        verts.push(FxMeshVertex {
            pos: [c * r_bottom, -half_h, s * r_bottom],
            normal: n,
        });
        verts.push(FxMeshVertex {
            pos: [c * r_top, half_h, s * r_top],
            normal: n,
        });
    }
    for i in 0..sides {
        let i0 = i * 2;
        let i1 = ((i + 1) % sides) * 2;
        indices.extend_from_slice(&[i0, i1, i1 + 1, i0, i1 + 1, i0 + 1]);
    }
    let top_center = verts.len() as u32;
    verts.push(FxMeshVertex {
        pos: [0.0, half_h, 0.0],
        normal: [0.0, 1.0, 0.0],
    });
    let bot_center = verts.len() as u32;
    verts.push(FxMeshVertex {
        pos: [0.0, -half_h, 0.0],
        normal: [0.0, -1.0, 0.0],
    });
    for i in 0..sides {
        let i0 = i * 2;
        let i1 = ((i + 1) % sides) * 2;
        indices.extend_from_slice(&[top_center, i0 + 1, i1 + 1]);
        indices.extend_from_slice(&[bot_center, i1, i0]);
    }
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-cyl-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-cyl-ib"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    StaticMeshGpu {
        vb,
        ib,
        index_count: indices.len() as u32,
    }
}

pub(super) fn build_box_mesh(device: &wgpu::Device, half: Vec3) -> StaticMeshGpu {
    use wgpu::util::DeviceExt;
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
            verts.push(FxMeshVertex { pos: p, normal: n });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-box-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-box-ib"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    StaticMeshGpu {
        vb,
        ib,
        index_count: indices.len() as u32,
    }
}
