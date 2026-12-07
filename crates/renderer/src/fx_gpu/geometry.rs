use glam::Vec3;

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
        ([0.0, 0.0, 1.0], [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]]),
        ([0.0, 0.0, -1.0], [[hx, -hy, -hz], [-hx, -hy, -hz], [-hx, hy, -hz], [hx, hy, -hz]]),
        ([1.0, 0.0, 0.0], [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]]),
        ([-1.0, 0.0, 0.0], [[-hx, -hy, -hz], [-hx, -hy, hz], [-hx, hy, hz], [-hx, hy, -hz]]),
        ([0.0, 1.0, 0.0], [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]]),
        ([0.0, -1.0, 0.0], [[-hx, -hy, -hz], [hx, -hy, -hz], [hx, -hy, hz], [-hx, -hy, hz]]),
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
