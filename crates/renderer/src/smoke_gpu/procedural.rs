use std::sync::OnceLock;

use glam::Vec3;
use rayon::prelude::*;
use vibe_cs_source_assets::{
    NativeNoiseTexture2d, NativeNoiseVolume3d, generate_procedural_blue_noise_2d,
};

use super::types::{
    SMOKE_BLAST_ROOF_CLEARANCE_MIN, SMOKE_BLAST_ROOF_REACH, SMOKE_CELL_SIZE, SMOKE_GRID_EDGE,
    SmokeVoxelRun, push_run,
};
use crate::decals_gpu::WorldCollisionBvh;

/// Generates a CS2-style billowing 32³ procedural flood-fill smoke volume (`(core, expanded)`)
/// when demo `smoke_field` voxel cells are unavailable.
#[must_use]
pub fn generate_procedural_smoke_voxels(
    seed: u64,
    radius: f32,
    age_sec: f32,
) -> (Vec<SmokeVoxelRun>, Vec<SmokeVoxelRun>) {
    let bloom = smoothstep(0.0, 1.15, age_sec).max(0.18);
    let r = (radius.clamp(48.0, 220.0) * bloom).max(24.0);
    let r_z = r * 0.78;
    let phase = ((seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as f32) * 1e-6;

    let mut core = Vec::new();
    let mut expanded = Vec::new();
    let half = SMOKE_GRID_EDGE as f32 * 0.5;

    for z in 0..SMOKE_GRID_EDGE {
        // CS2 smoke rests slightly above its ground detonation point (z offset ~ +28 Source units).
        let sz = (z as f32 + 0.5 - half) * SMOKE_CELL_SIZE - r_z * 0.28;
        if sz < -r_z * 0.85 || sz > r_z * 1.18 {
            continue;
        }
        for y in 0..SMOKE_GRID_EDGE {
            let sy = (y as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
            if sy.abs() > r * 1.25 {
                continue;
            }
            for x in 0..SMOKE_GRID_EDGE {
                let sx = (x as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
                if sx.abs() > r * 1.25 {
                    continue;
                }
                let nx = sx / r;
                let ny = sy / r;
                let nz = sz / r_z;
                // Deterministic multi-lobe CS2 billowing shape.
                let lobe = 0.14
                    * ((nx * 2.4 + phase).sin() * (ny * 2.1 - phase * 0.7).cos()
                        + (nz * 2.7 + phase * 1.3).sin() * 0.65);
                let dist = (nx * nx + ny * ny + nz * nz).sqrt() - lobe;
                if dist > 1.12 {
                    continue;
                }
                let idx = (x + SMOKE_GRID_EDGE * (y + SMOKE_GRID_EDGE * z)) as u16;
                let exp_d = ((1.0 - smoothstep(0.55, 1.12, dist)) * 255.0).round() as u8;
                if exp_d > 0 {
                    push_run(&mut expanded, idx, exp_d);
                }
                let core_d = ((1.0 - smoothstep(0.32, 0.86, dist)) * 255.0).round() as u8;
                if core_d > 0 {
                    push_run(&mut core, idx, core_d);
                }
            }
        }
    }
    (core, expanded)
}

/// Smooth CS2 smoke bloom-in (`0..0.45s`) and dissipation fade-out (`duration - 2.2s .. duration`).
#[must_use]
pub fn smoke_lifecycle_opacity(age_sec: f32, duration_sec: f32) -> f32 {
    if age_sec < 0.0 || duration_sec <= 0.0 || age_sec >= duration_sec {
        return 0.0;
    }
    let fade_in = smoothstep(0.0, 0.45, age_sec);
    let fade_start = (duration_sec - 2.2).max(0.5);
    let fade_out = 1.0 - smoothstep(fade_start, duration_sec, age_sec);
    (fade_in * fade_out).clamp(0.0, 1.0)
}

pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn dist_point_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared().max(1e-6);
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Evaluates overhead solid roof clearance and cover factor (`[0, 1]`) for an HE grenade blast
/// at `position_world` matching `968dc392:smokeBlast.ts:402-404` & `mapRoof.ts::roofClearance`.
///
/// Returns `(clearance_units, cover)` where `cover = 1.0 - smoothstep(150.0, 280.0, clearance)`.
#[must_use]
pub fn eval_he_roof_clearance(bvh: Option<&WorldCollisionBvh>, position_world: Vec3) -> (f32, f32) {
    let Some(bvh) = bvh else {
        return (SMOKE_BLAST_ROOF_REACH, 0.0);
    };
    let clearance = bvh
        .raycast(
            position_world + Vec3::Y * 0.5,
            Vec3::Y,
            SMOKE_BLAST_ROOF_REACH,
        )
        .map_or(SMOKE_BLAST_ROOF_REACH, |hit| {
            (hit.t + 0.5).clamp(0.0, SMOKE_BLAST_ROOF_REACH)
        });
    let cover = 1.0 - smoothstep(SMOKE_BLAST_ROOF_CLEARANCE_MIN, SMOKE_BLAST_ROOF_REACH, clearance);
    (clearance, cover)
}

/// Process-cached `128³` tileable 3D turbulence noise and `256²` blue-noise dither fallback
/// matching CS2 native texture dimensions (Part A P2).
pub(super) fn cached_procedural_smoke_noise() -> &'static (NativeNoiseVolume3d, NativeNoiseTexture2d) {
    static CACHE: OnceLock<(NativeNoiseVolume3d, NativeNoiseTexture2d)> = OnceLock::new();
    CACHE.get_or_init(|| {
        let noise_3d = generate_fast_procedural_smoke_noise_128();
        let blue_noise = generate_fast_procedural_blue_noise_256();
        (noise_3d, blue_noise)
    })
}

fn generate_fast_procedural_smoke_noise_128() -> NativeNoiseVolume3d {
    const EDGE: usize = 128;
    let inv = 1.0 / EDGE as f32;
    let mut data = vec![0u8; EDGE * EDGE * EDGE * 2];
    data.par_chunks_mut(EDGE * EDGE * 2)
        .enumerate()
        .for_each(|(z, slice)| {
            let w = (z as f32 + 0.5) * inv;
            for y in 0..EDGE {
                let v = (y as f32 + 0.5) * inv;
                let row_off = y * EDGE * 2;
                for x in 0..EDGE {
                    let u = (x as f32 + 0.5) * inv;
                    let low = tileable_value_noise_3d(u, v, w, 4, 0x1A2B_3C4D);
                    let mid = tileable_value_noise_3d(u, v, w, 8, 0x5E6F_7081);
                    let hi = tileable_value_noise_3d(u, v, w, 16, 0x92A3_B4C5);
                    let fine = tileable_value_noise_3d(u, v, w, 32, 0xD6E7_F809);
                    // Scale procedural fallback RG to match CS2's shipped `worley_perlin_z0000`
                    // distribution (mean R ≈ 19/255, G ≈ 38/255) so `smoke_noise_height`
                    // (`dot(rg, vec2(1.0, 0.95)) * 4.83`) produces identical billowing contrast.
                    let shape = (low * 0.52 + mid * 0.32 + hi * 0.16).clamp(0.0, 1.0) * 0.15;
                    let detail = (mid * 0.45 + hi * 0.35 + fine * 0.20).clamp(0.0, 1.0) * 0.30;
                    slice[row_off + x * 2] = (shape * 255.0).round() as u8;
                    slice[row_off + x * 2 + 1] = (detail * 255.0).round() as u8;
                }
            }
        });
    NativeNoiseVolume3d {
        dims: [EDGE as u32, EDGE as u32, EDGE as u32],
        data,
    }
}

fn generate_fast_procedural_blue_noise_256() -> NativeNoiseTexture2d {
    // Expand a true toroidal Void-and-Cluster 64² blue-noise tile to 256² with golden-ratio
    // per-tile phase offsets so it stays <5ms while providing full 256² blue-noise dithering.
    const TILE: usize = 64;
    const EDGE: usize = 256;
    let base = generate_procedural_blue_noise_2d(TILE as u32);
    let mut data = vec![0u8; EDGE * EDGE];
    for y in 0..EDGE {
        let ty = y / TILE;
        let ly = y % TILE;
        for x in 0..EDGE {
            let tx = x / TILE;
            let lx = x % TILE;
            let base_val = f32::from(base.data[ly * TILE + lx]) / 255.0;
            let shift = ((tx * 7 + ty * 13) as f32 * 0.618_034).fract();
            let v = (base_val + shift).fract();
            data[y * EDGE + x] = (v * 255.0).round() as u8;
        }
    }
    NativeNoiseTexture2d {
        dims: [EDGE as u32, EDGE as u32],
        data,
    }
}

#[inline]
fn hash_lattice_3d(x: u32, y: u32, z: u32, seed: u32) -> f32 {
    let mut h = x
        .wrapping_mul(0x27D4_EB2D)
        ^ y.wrapping_mul(0x1656_67B1)
        ^ z.wrapping_mul(0x9E37_79B9)
        ^ seed;
    h ^= h >> 15;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[inline]
fn tileable_value_noise_3d(u: f32, v: f32, w: f32, freq: u32, seed: u32) -> f32 {
    let f = freq as f32;
    let px = u * f;
    let py = v * f;
    let pz = w * f;
    let x0 = (px.floor() as u32) % freq;
    let y0 = (py.floor() as u32) % freq;
    let z0 = (pz.floor() as u32) % freq;
    let x1 = (x0 + 1) % freq;
    let y1 = (y0 + 1) % freq;
    let z1 = (z0 + 1) % freq;
    let fx = px.fract();
    let fy = py.fract();
    let fz = pz.fract();
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let sz = fz * fz * (3.0 - 2.0 * fz);

    let c000 = hash_lattice_3d(x0, y0, z0, seed);
    let c100 = hash_lattice_3d(x1, y0, z0, seed);
    let c010 = hash_lattice_3d(x0, y1, z0, seed);
    let c110 = hash_lattice_3d(x1, y1, z0, seed);
    let c001 = hash_lattice_3d(x0, y0, z1, seed);
    let c101 = hash_lattice_3d(x1, y0, z1, seed);
    let c011 = hash_lattice_3d(x0, y1, z1, seed);
    let c111 = hash_lattice_3d(x1, y1, z1, seed);

    let c00 = c000 + (c100 - c000) * sx;
    let c10 = c010 + (c110 - c010) * sx;
    let c01 = c001 + (c101 - c001) * sx;
    let c11 = c011 + (c111 - c011) * sx;
    let c0 = c00 + (c10 - c00) * sy;
    let c1 = c01 + (c11 - c01) * sy;
    c0 + (c1 - c0) * sz
}

pub(super) fn upload_noise_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    vol: &NativeNoiseVolume3d,
) -> (wgpu::Texture, wgpu::TextureView, [u32; 3]) {
    let [w, h, d] = vol.dims;
    let (w, h, d, bytes) = if w > 0 && h > 0 && d > 0 && vol.data.len() == (w * h * d * 2) as usize
    {
        (w, h, d, vol.data.as_slice())
    } else {
        (1, 1, 1, [128u8, 128u8].as_slice())
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-noise-3d"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rg8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 2),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    });
    (tex, view, [w, h, d])
}

pub(super) fn upload_blue_noise_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bn: &NativeNoiseTexture2d,
) -> (wgpu::Texture, wgpu::TextureView, [u32; 2]) {
    let [w, h] = bn.dims;
    let (w, h, bytes) = if w > 0 && h > 0 && bn.data.len() == (w * h) as usize {
        (w, h, bn.data.as_slice())
    } else {
        (1, 1, [128u8].as_slice())
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-blue-noise-2d"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view, [w, h])
}
