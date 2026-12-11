//! RGB9_E5 encoding/decoding and CPU-side 6-direction actor light probe evaluation.

use glam::Vec3;
use vibe_cs_source_assets::{NativeActorProbes, NativeProbeVolume};

use super::{CUBE_FACE_COUNT, probe_edge_fade_dists};

/// Decodes one packed `RGB9_E5` shared-exponent word into linear floating-point RGB.
#[must_use]
pub fn decode_rgb9e5(word: u32) -> [f32; 3] {
    let r = (word & 0x1ff) as f32;
    let g = ((word >> 9) & 0x1ff) as f32;
    let b = ((word >> 18) & 0x1ff) as f32;
    let exp = ((word >> 27) & 0x1f) as i32 - 15 - 9;
    let scale = 2.0_f32.powi(exp);
    [r * scale, g * scale, b * scale]
}

/// Encodes linear non-negative RGB into `RGB9_E5` (useful for tests and procedural probes).
#[must_use]
pub fn encode_rgb9e5(rgb: [f32; 3]) -> u32 {
    let r = rgb[0].clamp(0.0, 65408.0);
    let g = rgb[1].clamp(0.0, 65408.0);
    let b = rgb[2].clamp(0.0, 65408.0);
    let max_c = r.max(g).max(b);
    if max_c < 1e-9 {
        return 0;
    }
    let exp_shared = ((max_c.log2().floor() as i32 + 1).max(-15) + 15).clamp(0, 31);
    let denom = 2.0_f32.powi(exp_shared - 15 - 9);
    let max_m = (max_c / denom + 0.5).floor() as u32;
    let exp_final = if max_m >= 512 {
        (exp_shared + 1).min(31)
    } else {
        exp_shared
    };
    let final_denom = 2.0_f32.powi(exp_final - 15 - 9);
    let rm = ((r / final_denom + 0.5).floor() as u32).min(511);
    let gm = ((g / final_denom + 0.5).floor() as u32).min(511);
    let bm = ((b / final_denom + 0.5).floor() as u32).min(511);
    rm | (gm << 9) | (bm << 18) | ((exp_final as u32) << 27)
}

/// Source units the probe-volume lookup is lifted along the surface normal, matching
/// `evaluate_actor_probe` in `actor_pbr.wgsl` (CS2 `lighting_lpv` offset). Without it, feet and
/// shoulders touching floors, walls and Inferno arch reveals read probes embedded in geometry.
pub(super) const ACTOR_PROBE_NORMAL_LIFT: f32 = 2.0;

/// CPU-side reference evaluation of 6-direction probe irradiance and sun visibility at a
/// renderer Y-up `world_pos` along `world_normal` (mirrors the WGSL `edge_fade_dists` volume blend,
/// normal lift and face weighting; volume texels are read at the nearest cell centre).
#[must_use]
pub fn evaluate_probes_cpu(
    probes: &NativeActorProbes,
    world_pos: Vec3,
    world_normal: Vec3,
) -> [f32; 4] {
    let src_p = Vec3::new(world_pos.x, -world_pos.z, world_pos.y);
    let src_n = Vec3::new(world_normal.x, -world_normal.z, world_normal.y).normalize_or_zero();
    let lifted = world_pos + world_normal * ACTOR_PROBE_NORMAL_LIFT;
    let lifted_p = Vec3::new(lifted.x, -lifted.z, lifted.y);

    if !probes.volumes.is_empty() {
        let fades: Vec<[f32; 3]> = probes.volumes.iter().map(probe_edge_fade_dists).collect();
        if let Some(sample) = blend_volumes_cpu(&probes.volumes, &fades, lifted_p, src_n) {
            return sample;
        }
    }

    if let Some(grid) = &probes.grid {
        let [dx, dy, dz] = grid.dimensions;
        if dx > 0 && dy > 0 && dz > 0 && grid.step > 0.0 {
            let ix = (((src_p.x - grid.origin[0]) / grid.step).floor() as i32)
                .clamp(0, dx as i32 - 1) as usize;
            let iy = (((src_p.y - grid.origin[1]) / grid.step).floor() as i32)
                .clamp(0, dy as i32 - 1) as usize;
            let iz = (((src_p.z - grid.origin[2]) / grid.step).floor() as i32)
                .clamp(0, dz as i32 - 1) as usize;
            let cell = ix + (dx as usize) * (iy + (dy as usize) * iz);
            if let Some(&px) = grid.data.get(cell) {
                let r = f32::from(px[0]) / 255.0;
                let g = f32::from(px[1]) / 255.0;
                let b = f32::from(px[2]) / 255.0;
                let a = f32::from(px[3]) / 255.0;
                return [r * r * 4.0, g * g * 4.0, b * b * 4.0, a];
            }
        }
    }

    [0.5, 0.5, 0.5, 1.0]
}

/// Most probe volumes one lookup blends (`ACTOR_PROBE_MAX_BLEND` in `actor_pbr.wgsl`).
pub(super) const ACTOR_PROBE_MAX_BLEND: u32 = 4;

/// Box-local `[0, 1]^3` coordinates of Source-space `p` in `vol` and the box's absolute extents.
fn volume_local(vol: &NativeProbeVolume, p: Vec3) -> (Vec3, Vec3) {
    let mut q = [0.0f32; 3];
    let mut ext = [0.0f32; 3];
    for axis in 0..3 {
        let row = vol.rows[axis];
        let min_s = vol.mins[axis] * vol.scales[axis];
        let extent = (vol.maxs[axis] - vol.mins[axis]) * vol.scales[axis];
        let safe_ext = if extent.abs() > 1e-6 { extent } else { 1e-6 };
        let proj = row[0] * (p.x - vol.origin[0])
            + row[1] * (p.y - vol.origin[1])
            + row[2] * (p.z - vol.origin[2]);
        q[axis] = (proj - min_s) / safe_ext;
        ext[axis] = safe_ext.abs();
    }
    (Vec3::from_array(q), Vec3::from_array(ext))
}

/// `edge_fade_dists` weight at box-local `q` (`map_render::probes::Volume::fade`): per axis the
/// distance to the nearest face over the fade distance, clamped to 1 (1 when the fade is 0),
/// multiplied across the three axes.
#[must_use]
pub(super) fn volume_fade(q: Vec3, extents: Vec3, fade: [f32; 3]) -> f32 {
    (0..3)
        .map(|axis| {
            if fade[axis] <= 0.0 {
                return 1.0;
            }
            let inside = q[axis].min(1.0 - q[axis]).max(0.0) * extents[axis];
            (inside / fade[axis]).min(1.0)
        })
        .product()
}

/// CS2 `lighting_lpv` volume blend at Source-space `p`: the volumes holding the point are taken in
/// priority order, each weighted by its edge fade out of what the ones before it left, and the last
/// one taken holds the remainder (`map_render::probes::Probes::sample`). Outside every volume the
/// nearest one answers alone.
#[must_use]
pub(super) fn blend_volumes_cpu(
    volumes: &[NativeProbeVolume],
    fades: &[[f32; 3]],
    p: Vec3,
    src_n: Vec3,
) -> Option<[f32; 4]> {
    let mut acc = [0.0f32; 4];
    let mut left = 1.0f32;
    let mut last: Option<[f32; 4]> = None;
    let mut holders = 0u32;
    let mut nearest: Option<(usize, Vec3)> = None;
    let mut nearest_dist_sq = f32::MAX;
    for (i, vol) in volumes.iter().enumerate() {
        let (q, ext) = volume_local(vol, p);
        let dist_sq = ((q - q.clamp(Vec3::ZERO, Vec3::ONE)) * ext).length_squared();
        if dist_sq == 0.0 {
            let Some(sample) = sample_volume_cpu(vol, q, src_n) else {
                continue;
            };
            let fade = fades.get(i).copied().unwrap_or([0.0; 3]);
            let share = left * volume_fade(q, ext, fade);
            for (sum, value) in acc.iter_mut().zip(sample) {
                *sum += share * value;
            }
            left -= share;
            last = Some(sample);
            holders += 1;
            if left <= 0.0 || holders >= ACTOR_PROBE_MAX_BLEND {
                break;
            }
        } else if holders == 0 && dist_sq < nearest_dist_sq {
            nearest_dist_sq = dist_sq;
            nearest = Some((i, q));
        }
    }
    if let Some(last) = last {
        return Some(std::array::from_fn(|c| acc[c] + left * last[c]));
    }
    let (i, q) = nearest?;
    sample_volume_cpu(&volumes[i], q, src_n)
}

/// One volume's 6-direction irradiance and sun visibility at box-local `uv` (nearest cell).
fn sample_volume_cpu(vol: &NativeProbeVolume, uv: Vec3, src_n: Vec3) -> Option<[f32; 4]> {
    let [nx, ny, nz] = vol.dimensions;
    if nx == 0 || ny == 0 || nz == 0 {
        return None;
    }
    let ix = ((uv.x * nx as f32).floor() as i32).clamp(0, nx as i32 - 1) as usize;
    let iy = ((uv.y * ny as f32).floor() as i32).clamp(0, ny as i32 - 1) as usize;
    let iz = ((uv.z * nz as f32).floor() as i32).clamp(0, nz as i32 - 1) as usize;
    let cell = ix + (nx as usize) * (iy + (ny as usize) * iz);
    let base = cell * CUBE_FACE_COUNT;
    if base + CUBE_FACE_COUNT > vol.irradiance_rgb9e5.len() {
        return None;
    }
    let fx = decode_rgb9e5(vol.irradiance_rgb9e5[base + usize::from(src_n.x < 0.0) * 3]);
    let fy = decode_rgb9e5(vol.irradiance_rgb9e5[base + 1 + usize::from(src_n.y < 0.0) * 3]);
    let fz = decode_rgb9e5(vol.irradiance_rgb9e5[base + 2 + usize::from(src_n.z < 0.0) * 3]);
    let (nx2, ny2, nz2) = (src_n.x * src_n.x, src_n.y * src_n.y, src_n.z * src_n.z);
    let sun_byte = if vol.sun.len() == 1 {
        vol.sun[0]
    } else {
        vol.sun.get(cell).copied().unwrap_or(255)
    };
    Some([
        fx[0] * nx2 + fy[0] * ny2 + fz[0] * nz2,
        fx[1] * nx2 + fy[1] * ny2 + fz[1] * nz2,
        fx[2] * nx2 + fy[2] * ny2 + fz[2] * nz2,
        f32::from(sun_byte) / 255.0,
    ])
}
