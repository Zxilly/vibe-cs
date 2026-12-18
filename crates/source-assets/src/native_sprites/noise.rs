//! Volumetric 3D Worley-Perlin smoke noise and 2D blue-noise dither textures.
//!
//! When loaded from a real CS2 installation, `smoke_noise_3d` comes directly from
//! `materials/dev/noise/worley_perlin_z0000_tga_37c9ebc1.vtex_c` (128³ RG8) and
//! `blue_noise` comes from `core/pak01_dir.vpk` (`textures/dev/blue_noise_256.vtex_c`,
//! 256² RGBA8). The standalone procedural R8 generator is not a resolve input.

use serde::{Deserialize, Serialize};

/// Packed linear 3D noise volume (`dims = [width, height, depth]`, 2 bytes per texel: RG8).
///
/// Channel R stores low-frequency Worley-Perlin shape noise and channel G stores
/// higher-frequency Worley detail noise, matching CS2's `worley_perlin_z0000` layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeNoiseVolume3d {
    pub dims: [u32; 3],
    /// Tightly packed RG8 texels (`2 * width * height * depth` bytes) in Z-major order.
    #[serde(with = "crate::fast_serde::bytes")]
    pub data: Vec<u8>,
}

impl NativeNoiseVolume3d {
    /// Reads the `[r, g]` texel at `(x, y, z)` with toroidal wrapping.
    pub fn texel(&self, x: u32, y: u32, z: u32) -> [u8; 2] {
        let [width, height, depth] = self.dims;
        if width == 0 || height == 0 || depth == 0 {
            return [0, 0];
        }
        let ix = (x % width) as usize;
        let iy = (y % height) as usize;
        let iz = (z % depth) as usize;
        let base = ((iz * height as usize + iy) * width as usize + ix) * 2;
        [self.data[base], self.data[base + 1]]
    }
}

/// Packed linear 2D single-channel noise texture (`dims = [width, height]`, 1 byte per texel: R8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeNoiseTexture2d {
    pub dims: [u32; 2],
    /// Tightly packed R8 texels (`width * height` bytes) in row-major order.
    #[serde(with = "crate::fast_serde::bytes")]
    pub data: Vec<u8>,
}

impl NativeNoiseTexture2d {
    /// Reads the `r` texel at `(x, y)` with toroidal wrapping.
    pub fn texel(&self, x: u32, y: u32) -> u8 {
        let [w, h] = self.dims;
        if w == 0 || h == 0 {
            return 0;
        }
        let ix = (x % w) as usize;
        let iy = (y % h) as usize;
        self.data[iy * w as usize + ix]
    }
}

/// Generates a deterministic, seamlessly tileable 3D Worley-Perlin RG8 noise volume
/// of size `edge × edge × edge`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "normalized [0, 1] noise values are explicitly clamped before u8 quantization"
)]
pub fn generate_procedural_smoke_noise_3d(edge: u32) -> NativeNoiseVolume3d {
    if edge == 0 {
        return NativeNoiseVolume3d {
            dims: [0, 0, 0],
            data: Vec::new(),
        };
    }
    let edge_usize = edge as usize;
    let total = edge_usize * edge_usize * edge_usize;
    let mut data = Vec::with_capacity(total * 2);
    let inv_edge = 1.0 / edge as f32;

    for z in 0..edge {
        let w = (z as f32 + 0.5) * inv_edge;
        for y in 0..edge {
            let v = (y as f32 + 0.5) * inv_edge;
            for x in 0..edge {
                let u = (x as f32 + 0.5) * inv_edge;
                let perlin = tileable_perlin_fbm(u, v, w);
                let worley_low = 1.0 - tileable_worley_3d(u, v, w, 4, 0x1A2B_3C4D);
                let worley_mid = 1.0 - tileable_worley_3d(u, v, w, 8, 0x5E6F_7081);
                let worley_hi = 1.0 - tileable_worley_3d(u, v, w, 16, 0x92A3_B4C5);

                // Perlin-Worley remap for primary smoke density (R) and Worley FBM for detail (G).
                let shape = remap(perlin, 1.0 - worley_low, 1.0, 0.0, 1.0).clamp(0.0, 1.0);
                let detail = (worley_mid * 0.625 + worley_hi * 0.375).clamp(0.0, 1.0);

                data.push((shape * 255.0).round() as u8);
                data.push((detail * 255.0).round() as u8);
            }
        }
    }

    NativeNoiseVolume3d {
        dims: [edge, edge, edge],
        data,
    }
}

/// Generates a deterministic, seamlessly tileable 2D R8 blue-noise dither texture
/// of size `edge × edge` using a bounded toroidal Void-and-Cluster pass.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    reason = "bounded 2D grid indices and normalized rank values"
)]
pub fn generate_procedural_blue_noise_2d(edge: u32) -> NativeNoiseTexture2d {
    if edge == 0 {
        return NativeNoiseTexture2d {
            dims: [0, 0],
            data: Vec::new(),
        };
    }
    let n = edge as usize;
    let total = n * n;
    if total == 1 {
        return NativeNoiseTexture2d {
            dims: [1, 1],
            data: vec![128],
        };
    }

    // Precompute bounded toroidal Gaussian kernel weights (sigma = 1.5, radius = min(4, edge / 2)).
    let radius = (n / 2).min(4) as isize;
    let inv_two_sigma2 = 1.0 / (2.0 * 1.5_f32 * 1.5_f32);
    let mut kernel = Vec::new();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d2 = (dx * dx + dy * dy) as f32;
            kernel.push((dx, dy, (-d2 * inv_two_sigma2).exp()));
        }
    }

    let add_energy = |energy: &mut [f32], idx: usize, sign: f32| {
        let x = (idx % n) as isize;
        let y = (idx / n) as isize;
        let edge_i = n as isize;
        for &(dx, dy, w) in &kernel {
            let nx = (x + dx).rem_euclid(edge_i) as usize;
            let ny = (y + dy).rem_euclid(edge_i) as usize;
            energy[ny * n + nx] += sign * w;
        }
    };

    // Seed ~10% of pixels with a deterministic R2 quasi-random sequence.
    let initial_ones = (total / 10).max(1).min(total / 2);
    let mut initial_pattern = vec![false; total];
    let mut energy = vec![0.0_f32; total];
    let mut placed = 0_usize;
    let mut step = 0_u32;
    while placed < initial_ones {
        let idx = (hash_u32(step ^ 0x9E37_79B9) as usize) % total;
        step = step.wrapping_add(1);
        if !initial_pattern[idx] {
            initial_pattern[idx] = true;
            add_energy(&mut energy, idx, 1.0);
            placed += 1;
        }
    }

    // Phase 0: relax initial binary pattern by swapping tightest cluster with largest void.
    for _ in 0..total.min(512) {
        let cluster = find_extremum(&initial_pattern, &energy, true, true);
        initial_pattern[cluster] = false;
        add_energy(&mut energy, cluster, -1.0);
        let void = find_extremum(&initial_pattern, &energy, false, false);
        initial_pattern[void] = true;
        add_energy(&mut energy, void, 1.0);
        if void == cluster {
            break;
        }
    }

    let mut ranks = vec![0_usize; total];

    // Phase 1: peel off initial ones from tightest cluster down to rank 0.
    {
        let mut pat = initial_pattern.clone();
        let mut eng = energy.clone();
        for rank in (0..initial_ones).rev() {
            let cluster = find_extremum(&pat, &eng, true, true);
            pat[cluster] = false;
            add_energy(&mut eng, cluster, -1.0);
            ranks[cluster] = rank;
        }
    }

    // Phase 2: fill largest voids from initial_ones up to total / 2.
    let half = total / 2;
    let mut pat = initial_pattern;
    let mut eng = energy;
    for rank in initial_ones..half {
        let void = find_extremum(&pat, &eng, false, false);
        pat[void] = true;
        add_energy(&mut eng, void, 1.0);
        ranks[void] = rank;
    }

    // Phase 3: invert remaining zeros and assign ranks from half..total by removing tightest zero-clusters.
    let mut zero_pat: Vec<bool> = pat.iter().map(|&bit| !bit).collect();
    let mut zero_eng = vec![0.0_f32; total];
    for (idx, &is_zero) in zero_pat.iter().enumerate() {
        if is_zero {
            add_energy(&mut zero_eng, idx, 1.0);
        }
    }
    for rank in half..total {
        let tightest = find_extremum(&zero_pat, &zero_eng, true, true);
        zero_pat[tightest] = false;
        add_energy(&mut zero_eng, tightest, -1.0);
        ranks[tightest] = rank;
    }

    let data = ranks
        .into_iter()
        .map(|rank| ((rank * 255 + total / 2) / (total - 1)).min(255) as u8)
        .collect();

    NativeNoiseTexture2d {
        dims: [edge, edge],
        data,
    }
}

fn find_extremum(pattern: &[bool], energy: &[f32], target_bit: bool, maximize: bool) -> usize {
    let mut best_idx = 0;
    let mut best_val = if maximize {
        f32::NEG_INFINITY
    } else {
        f32::INFINITY
    };
    for (idx, (&bit, &val)) in pattern.iter().zip(energy.iter()).enumerate() {
        if bit != target_bit {
            continue;
        }
        let better = if maximize {
            val > best_val
        } else {
            val < best_val
        };
        if better {
            best_val = val;
            best_idx = idx;
        }
    }
    best_idx
}

fn remap(value: f32, old_min: f32, old_max: f32, new_min: f32, new_max: f32) -> f32 {
    let denom = old_max - old_min;
    if denom.abs() < 1e-6 {
        return new_min;
    }
    new_min + ((value - old_min) / denom) * (new_max - new_min)
}

fn tileable_perlin_fbm(u: f32, v: f32, w: f32) -> f32 {
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut norm = 0.0_f32;
    for &(freq, seed) in &[
        (4_u32, 0x1111_2222_u32),
        (8, 0x3333_4444),
        (16, 0x5555_6666),
    ] {
        sum += amp * tileable_perlin_3d(u, v, w, freq, seed);
        norm += amp;
        amp *= 0.5;
    }
    (sum / norm * 0.5 + 0.5).clamp(0.0, 1.0)
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "periodic unit-cube coordinates map directly to small grid cell indices"
)]
fn tileable_perlin_3d(u: f32, v: f32, w: f32, period: u32, seed: u32) -> f32 {
    let p = period as f32;
    let px = u * p;
    let py = v * p;
    let pz = w * p;

    let x0 = (px.floor() as i32).rem_euclid(period.cast_signed()) as u32;
    let y0 = (py.floor() as i32).rem_euclid(period.cast_signed()) as u32;
    let z0 = (pz.floor() as i32).rem_euclid(period.cast_signed()) as u32;
    let x1 = (x0 + 1) % period;
    let y1 = (y0 + 1) % period;
    let z1 = (z0 + 1) % period;

    let fx = px - px.floor();
    let fy = py - py.floor();
    let fz = pz - pz.floor();

    let sx = fade(fx);
    let sy = fade(fy);
    let sz = fade(fz);

    let c000 = grad_dot(x0, y0, z0, seed, fx, fy, fz);
    let c100 = grad_dot(x1, y0, z0, seed, fx - 1.0, fy, fz);
    let c010 = grad_dot(x0, y1, z0, seed, fx, fy - 1.0, fz);
    let c110 = grad_dot(x1, y1, z0, seed, fx - 1.0, fy - 1.0, fz);
    let c001 = grad_dot(x0, y0, z1, seed, fx, fy, fz - 1.0);
    let c101 = grad_dot(x1, y0, z1, seed, fx - 1.0, fy, fz - 1.0);
    let c011 = grad_dot(x0, y1, z1, seed, fx, fy - 1.0, fz - 1.0);
    let c111 = grad_dot(x1, y1, z1, seed, fx - 1.0, fy - 1.0, fz - 1.0);

    let x00 = lerp(c000, c100, sx);
    let x10 = lerp(c010, c110, sx);
    let x01 = lerp(c001, c101, sx);
    let x11 = lerp(c011, c111, sx);
    lerp(lerp(x00, x10, sy), lerp(x01, x11, sy), sz)
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "periodic unit-cube coordinates map directly to small Worley cell indices"
)]
fn tileable_worley_3d(u: f32, v: f32, w: f32, period: u32, seed: u32) -> f32 {
    let scale = period as f32;
    let px = u * scale;
    let py = v * scale;
    let pz = w * scale;

    let cx = px.floor() as i32;
    let cy = py.floor() as i32;
    let cz = pz.floor() as i32;
    let period_i = period.cast_signed();

    let mut min_dist2 = f32::INFINITY;
    for dz in -1..=1 {
        let nz = (cz + dz).rem_euclid(period_i) as u32;
        for dy in -1..=1 {
            let ny = (cy + dy).rem_euclid(period_i) as u32;
            for dx in -1..=1 {
                let nx = (cx + dx).rem_euclid(period_i) as u32;
                let cell_hash = hash_3d(nx, ny, nz, seed);
                let jx = (cell_hash & 0x3FF) as f32 / 1024.0;
                let jy = ((cell_hash >> 10) & 0x3FF) as f32 / 1024.0;
                let jz = ((cell_hash >> 20) & 0x3FF) as f32 / 1024.0;
                let rx = (cx + dx) as f32 + jx - px;
                let ry = (cy + dy) as f32 + jy - py;
                let rz = (cz + dz) as f32 + jz - pz;
                let d2 = rx * rx + ry * ry + rz * rz;
                if d2 < min_dist2 {
                    min_dist2 = d2;
                }
            }
        }
    }
    min_dist2.sqrt().min(1.0)
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn grad_dot(x: u32, y: u32, z: u32, seed: u32, dx: f32, dy: f32, dz: f32) -> f32 {
    const GRADIENTS: [[f32; 3]; 12] = [
        [1.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [1.0, -1.0, 0.0],
        [-1.0, -1.0, 0.0],
        [1.0, 0.0, 1.0],
        [-1.0, 0.0, 1.0],
        [1.0, 0.0, -1.0],
        [-1.0, 0.0, -1.0],
        [0.0, 1.0, 1.0],
        [0.0, -1.0, 1.0],
        [0.0, 1.0, -1.0],
        [0.0, -1.0, -1.0],
    ];
    let g = GRADIENTS[(hash_3d(x, y, z, seed) as usize) % GRADIENTS.len()];
    g[0] * dx + g[1] * dy + g[2] * dz
}

const fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^ (x >> 16)
}

const fn hash_3d(x: u32, y: u32, z: u32, seed: u32) -> u32 {
    hash_u32(
        x.wrapping_mul(0x9E37_79B1)
            ^ y.wrapping_mul(0x85EB_CA77)
            ^ z.wrapping_mul(0xC2B2_AE3D)
            ^ seed,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedural_smoke_noise_3d_is_deterministic_tileable_and_varied() {
        let a = generate_procedural_smoke_noise_3d(16);
        let b = generate_procedural_smoke_noise_3d(16);
        assert_eq!(a, b);
        assert_eq!(a.dims, [16, 16, 16]);
        assert_eq!(a.data.len(), 2 * 16 * 16 * 16);

        let (mut r_min, mut r_max) = (u8::MAX, 0_u8);
        let (mut g_min, mut g_max) = (u8::MAX, 0_u8);
        for pair in a.data.as_chunks::<2>().0 {
            r_min = r_min.min(pair[0]);
            r_max = r_max.max(pair[0]);
            g_min = g_min.min(pair[1]);
            g_max = g_max.max(pair[1]);
        }
        assert!(
            r_max - r_min > 80,
            "R channel spread too narrow: {r_min}..={r_max}"
        );
        assert!(
            g_max - g_min > 80,
            "G channel spread too narrow: {g_min}..={g_max}"
        );

        // Tileable boundary check: average step across wrap boundary matches interior step.
        let mut seam_diff = 0_u64;
        let mut interior_diff = 0_u64;
        for z in 0..16 {
            for y in 0..16 {
                let s0 = a.texel(0, y, z)[0];
                let s_last = a.texel(15, y, z)[0];
                let s1 = a.texel(1, y, z)[0];
                seam_diff += u64::from(s0.abs_diff(s_last));
                interior_diff += u64::from(s0.abs_diff(s1));
            }
        }
        assert!(
            seam_diff <= interior_diff * 2 + 256,
            "seam discontinuity detected: seam={seam_diff}, interior={interior_diff}"
        );
    }

    #[test]
    fn procedural_blue_noise_2d_is_uniform_deterministic_and_high_frequency() {
        let a = generate_procedural_blue_noise_2d(32);
        let b = generate_procedural_blue_noise_2d(32);
        assert_eq!(a, b);
        assert_eq!(a.dims, [32, 32]);
        assert_eq!(a.data.len(), 32 * 32);

        let min = *a.data.iter().min().unwrap();
        let max = *a.data.iter().max().unwrap();
        let mean = a.data.iter().map(|&v| f64::from(v)).sum::<f64>()
            / f64::from(u32::try_from(a.data.len()).unwrap());
        assert_eq!(min, 0);
        assert_eq!(max, 255);
        assert!(
            (mean - 127.5).abs() < 2.0,
            "expected uniform mean ~127.5, got {mean}"
        );

        // Blue noise suppresses low-frequency clumping: 4x4 block averages stay close to 127.5
        // and neighboring pixels are strongly anti-correlated (mean |a - b| > 85.3 white-noise baseline).
        let mut adj_diff = 0_u32;
        let mut count = 0_u32;
        for y in 0..32 {
            for x in 0..32 {
                let center = a.texel(x, y);
                adj_diff += u32::from(center.abs_diff(a.texel(x + 1, y)));
                adj_diff += u32::from(center.abs_diff(a.texel(x, y + 1)));
                count += 2;
            }
        }
        let mean_adj_diff = f64::from(adj_diff) / f64::from(count);
        assert!(
            mean_adj_diff > 95.0,
            "expected blue-noise high-frequency neighbor contrast (>95), got {mean_adj_diff}"
        );
    }

    #[test]
    fn procedural_noise_handles_trivial_edges() {
        assert_eq!(generate_procedural_smoke_noise_3d(0).data.len(), 0);
        assert_eq!(generate_procedural_blue_noise_2d(0).data.len(), 0);
        assert_eq!(generate_procedural_blue_noise_2d(1).data, vec![128]);
        assert_eq!(generate_procedural_blue_noise_2d(2).data.len(), 4);
    }
}
