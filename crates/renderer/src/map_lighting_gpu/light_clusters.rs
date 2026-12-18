//! Screen-space froxel cluster grid for baked local lights.
//!
//! Each frame [`LightClusterGrid::build`] bins the active lights' bounding spheres into a
//! `16x9x16` (x, y, log-depth) grid in the main camera's clip space. Every cell stores up to
//! [`CLUSTER_MAX_LIGHTS`] active-light slots packed as bytes (`0xFF` terminated) so the grid
//! fits in a single uniform buffer bound at `@binding(15)` of the lighting group.
//! `map_full.wgsl` / `actor_pbr.wgsl` evaluate only the lights listed in the fragment's cell.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};
use wgpu::util::DeviceExt;

pub const CLUSTER_X: usize = 16;
pub const CLUSTER_Y: usize = 9;
pub const CLUSTER_Z: usize = 16;
pub const CLUSTER_COUNT: usize = CLUSTER_X * CLUSTER_Y * CLUSTER_Z;
/// Light slots per cluster cell (bytes packed into one `vec4<u32>`).
pub const CLUSTER_MAX_LIGHTS: usize = 16;
/// Clip-space `w` of the first depth-slice boundary; slice 0 spans `(0, CLUSTER_NEAR * k]`.
pub(super) const CLUSTER_NEAR: f32 = 4.0;
/// Clip-space `w` of the last depth slice boundary (further fragments clamp to the last slice).
pub(super) const CLUSTER_FAR: f32 = 8192.0;
const EMPTY_WORD: u32 = u32::MAX;
const EDGE_PAD: f32 = 1e-3;

/// `slice = floor(ln(w / near) * scale)`, shared with the WGSL lookup via `cluster_params.y`.
pub(super) fn cluster_depth_scale() -> f32 {
    CLUSTER_Z as f32 / (CLUSTER_FAR / CLUSTER_NEAR).ln()
}

fn depth_slice(w: f32) -> usize {
    let s = ((w / CLUSTER_NEAR).ln() * cluster_depth_scale()).floor();
    (s.max(0.0) as usize).min(CLUSTER_Z - 1)
}

fn tile(ndc: f32, n: usize) -> usize {
    let t = ((ndc.clamp(-1.0, 1.0) * 0.5 + 0.5) * n as f32).floor();
    (t.max(0.0) as usize).min(n - 1)
}

#[derive(Debug)]
/// CPU-side cluster grid mirrored into the `light_clusters` uniform buffer.
pub struct LightClusterGrid {
    pub cells: Vec<[u32; 4]>,
    counts: Vec<u8>,
}

impl Default for LightClusterGrid {
    fn default() -> Self {
        Self {
            cells: vec![[EMPTY_WORD; 4]; CLUSTER_COUNT],
            counts: vec![0; CLUSTER_COUNT],
        }
    }
}

impl LightClusterGrid {
    /// Rebuilds the grid from `(slot, center, radius)` spheres. Slots must be < 255 and are
    /// inserted in priority order, so a saturated cell keeps the highest-priority lights.
    pub fn build(&mut self, view_proj: Mat4, lights: impl Iterator<Item = (usize, Vec3, f32)>) {
        self.cells.fill([EMPTY_WORD; 4]);
        self.counts.fill(0);
        for (slot, center, radius) in lights {
            self.insert(view_proj, slot as u8, center, radius);
        }
    }

    /// Light slots stored in cell `(x, y, z)` (test/debug helper).
    pub fn cell_lights(&self, x: usize, y: usize, z: usize) -> Vec<u8> {
        let idx = (z * CLUSTER_Y + y) * CLUSTER_X + x;
        (0..self.counts[idx] as usize)
            .map(|k| ((self.cells[idx][k >> 2] >> ((k & 3) * 8)) & 0xFF) as u8)
            .collect()
    }

    fn insert(&mut self, view_proj: Mat4, slot: u8, center: Vec3, radius: f32) {
        let row3 = view_proj.row(3);
        let w_c = row3.dot(center.extend(1.0));
        let w_r = radius * row3.truncate().length();
        let w_hi = (w_c + w_r) * (1.0 + EDGE_PAD);
        if w_hi <= 0.0 {
            return;
        }
        let w_lo = ((w_c - w_r) * (1.0 - EDGE_PAD)).max(1e-4);
        let (z0, z1) = (depth_slice(w_lo), depth_slice(w_hi));

        // Conservative screen bounds: perspective image of the sphere's AABB corners.
        let mut lo = Vec2::splat(f32::INFINITY);
        let mut hi = Vec2::splat(f32::NEG_INFINITY);
        let mut crosses_eye = false;
        for c in 0..8u32 {
            let sign = Vec3::new(
                if c & 1 == 0 { -1.0 } else { 1.0 },
                if c & 2 == 0 { -1.0 } else { 1.0 },
                if c & 4 == 0 { -1.0 } else { 1.0 },
            );
            let clip = view_proj * (center + sign * radius).extend(1.0);
            if clip.w <= 1e-4 {
                crosses_eye = true;
                break;
            }
            let ndc = Vec2::new(clip.x, clip.y) / clip.w;
            lo = lo.min(ndc);
            hi = hi.max(ndc);
        }
        if crosses_eye {
            lo = Vec2::splat(-1.0);
            hi = Vec2::splat(1.0);
        } else if hi.x < -1.0 || lo.x > 1.0 || hi.y < -1.0 || lo.y > 1.0 {
            return;
        }
        let (x0, x1) = (
            tile(lo.x - EDGE_PAD, CLUSTER_X),
            tile(hi.x + EDGE_PAD, CLUSTER_X),
        );
        let (y0, y1) = (
            tile(lo.y - EDGE_PAD, CLUSTER_Y),
            tile(hi.y + EDGE_PAD, CLUSTER_Y),
        );
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let idx = (z * CLUSTER_Y + y) * CLUSTER_X + x;
                    let k = self.counts[idx] as usize;
                    if k >= CLUSTER_MAX_LIGHTS {
                        continue;
                    }
                    let shift = (k & 3) * 8;
                    let word = &mut self.cells[idx][k >> 2];
                    *word = (*word & !(0xFF << shift)) | (u32::from(slot) << shift);
                    self.counts[idx] += 1;
                }
            }
        }
    }
}

/// Official CS2 `compute_tile_cullbits.cs` WGSL (`core/shaders_vulkan_dir.vpk` CRC `0xb69043b5`).
pub const COMPUTE_TILE_CULLBITS_WGSL: &str = include_str!("../shaders/compute_tile_cullbits.wgsl");

/// Official CS2 `compute_depthbin_cullbits.cs` WGSL (`core/shaders_vulkan_dir.vpk` CRC `0x99275a4a`).
pub const COMPUTE_DEPTHBIN_CULLBITS_WGSL: &str =
    include_str!("../shaders/compute_depthbin_cullbits.wgsl");

/// Per-category range header shared by `compute_tile_cullbits.cs` and `compute_depthbin_cullbits.cs`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct CullCategoryGpu {
    pub out_base_word: u32,
    pub words_per_entry: u32,
    pub item_start: u32,
    pub item_end: u32,
}

/// Official 80-byte `g_CullItems` record (`_1935` in `compute_tile_cullbits.cs` / `compute_depthbin_cullbits.cs`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct CullItemGpu {
    pub plane_offset: u32,
    pub flags: u32,
    pub plane_count_0: u32,
    pub plane_count_1: u32,
    pub bounds_min_xy: [f32; 2],
    pub bounds_max_xy: [f32; 2],
    pub depth_min: f32,
    pub depth_max: f32,
    pub pad0: [f32; 2],
    pub conic_a: f32,
    pub conic_b: f32,
    pub conic_c: f32,
    pub conic_d: f32,
    pub conic_e: f32,
    pub conic_f: f32,
    pub conic_enabled: f32,
    pub pad1: f32,
}

const _: () = assert!(std::mem::size_of::<CullItemGpu>() == 80);

/// Uniform block for `compute_tile_cullbits.cs` (`CullParams_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct TileCullParamsGpu {
    pub tile_count_x: u32,
    pub tile_count_y: u32,
    pub pad0: u32,
    pub pad1: u32,
    pub tile_step: [f32; 2],
    pub tile_origin: [f32; 2],
    pub group_offsets: [u32; 4],
    pub categories: [CullCategoryGpu; 3],
}

/// Uniform block for `compute_depthbin_cullbits.cs` (`CullParams_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct DepthBinCullParamsGpu {
    pub bin_count: u32,
    pub depth_step: f32,
    pub depth_pad: f32,
    pub depth_origin: f32,
    pub group_offsets: [u32; 4],
    pub categories: [CullCategoryGpu; 3],
}

/// Packs a world-space bounding sphere into Valve's 80-byte [`CullItemGpu`] in clip/NDC space.
#[must_use]
pub fn pack_sphere_cull_item(view_proj: Mat4, center: Vec3, radius: f32) -> Option<CullItemGpu> {
    let row3 = view_proj.row(3);
    let w_c = row3.dot(center.extend(1.0));
    let w_r = radius * row3.truncate().length();
    let w_hi = (w_c + w_r) * (1.0 + EDGE_PAD);
    if w_hi <= 0.0 {
        return None;
    }
    let w_lo = ((w_c - w_r) * (1.0 - EDGE_PAD)).max(1e-4);

    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = Vec2::splat(f32::NEG_INFINITY);
    let mut crosses_eye = false;
    for c in 0..8u32 {
        let sign = Vec3::new(
            if c & 1 == 0 { -1.0 } else { 1.0 },
            if c & 2 == 0 { -1.0 } else { 1.0 },
            if c & 4 == 0 { -1.0 } else { 1.0 },
        );
        let clip = view_proj * (center + sign * radius).extend(1.0);
        if clip.w <= 1e-4 {
            crosses_eye = true;
            break;
        }
        let ndc = Vec2::new(clip.x, clip.y) / clip.w;
        lo = lo.min(ndc);
        hi = hi.max(ndc);
    }
    if crosses_eye {
        lo = Vec2::splat(-1.0);
        hi = Vec2::splat(1.0);
    } else if hi.x < -1.0 || lo.x > 1.0 || hi.y < -1.0 || lo.y > 1.0 {
        return None;
    }
    Some(CullItemGpu {
        bounds_min_xy: [lo.x - EDGE_PAD, lo.y - EDGE_PAD],
        bounds_max_xy: [hi.x + EDGE_PAD, hi.y + EDGE_PAD],
        depth_min: w_lo,
        depth_max: w_hi,
        ..CullItemGpu::default()
    })
}

/// GPU compute pipelines for CS2's `compute_tile_cullbits.cs` (`0xb69043b5`) and
/// `compute_depthbin_cullbits.cs` (`0x99275a4a`).
#[derive(Debug)]
pub struct GpuLightCullBits {
    tile_pipeline: wgpu::ComputePipeline,
    tile_bgl: wgpu::BindGroupLayout,
    depthbin_pipeline: wgpu::ComputePipeline,
    depthbin_bgl: wgpu::BindGroupLayout,
}

impl GpuLightCullBits {
    pub fn new(device: &wgpu::Device) -> Self {
        let tile_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("compute-tile-cullbits-wgsl"),
            source: wgpu::ShaderSource::Wgsl(COMPUTE_TILE_CULLBITS_WGSL.into()),
        });
        let depthbin_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("compute-depthbin-cullbits-wgsl"),
            source: wgpu::ShaderSource::Wgsl(COMPUTE_DEPTHBIN_CULLBITS_WGSL.into()),
        });
        let tile_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("compute-tile-cullbits-pipeline"),
            layout: None,
            module: &tile_shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let depthbin_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("compute-depthbin-cullbits-pipeline"),
            layout: None,
            module: &depthbin_shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let tile_bgl = tile_pipeline.get_bind_group_layout(0);
        let depthbin_bgl = depthbin_pipeline.get_bind_group_layout(0);
        Self {
            tile_pipeline,
            tile_bgl,
            depthbin_pipeline,
            depthbin_bgl,
        }
    }

    /// Dispatches `compute_tile_cullbits.cs` (`8x4` workgroups per 32-item word).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_tile_cull(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        params: &TileCullParamsGpu,
        cull_items: &wgpu::Buffer,
        cull_planes: &wgpu::Buffer,
        out_bits: &wgpu::Buffer,
        total_word_groups: u32,
    ) {
        if params.tile_count_x == 0 || params.tile_count_y == 0 || total_word_groups == 0 {
            return;
        }
        let ubo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tile-cull-params"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tile-cull-bg"),
            layout: &self.tile_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: cull_items.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: cull_planes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out_bits.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("compute-tile-cullbits-pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.tile_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(
            params.tile_count_x.div_ceil(8),
            params.tile_count_y.div_ceil(4),
            total_word_groups,
        );
    }

    /// Dispatches `compute_depthbin_cullbits.cs` (`32x1` workgroups per 32-item word).
    pub fn encode_depthbin_cull(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        params: &DepthBinCullParamsGpu,
        cull_items: &wgpu::Buffer,
        out_bits: &wgpu::Buffer,
        total_word_groups: u32,
    ) {
        if params.bin_count == 0 || total_word_groups == 0 {
            return;
        }
        let ubo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("depthbin-cull-params"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depthbin-cull-bg"),
            layout: &self.depthbin_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: cull_items.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: out_bits.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("compute-depthbin-cullbits-pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.depthbin_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(params.bin_count.div_ceil(32), total_word_groups, 1);
    }
}

#[cfg(test)]
mod gpu_cullbits_tests {
    use super::*;
    use crate::gpu::GpuContext;

    #[test]
    fn gpu_tile_and_depthbin_cullbits_execute_and_match_bounds() {
        let gpu = GpuContext::new(None).expect("headless GPU context");
        let cull = GpuLightCullBits::new(&gpu.device);

        // Item 0: 4-plane box x in [-1, 0], y in [-1, 0], depth [10, 50].
        // Item 1: conic disk centered at (0.75, 0.75) radius 0.35 -> -(x-0.75)^2 - (y-0.75)^2 + 0.35^2 >= 0, depth [80, 140].
        let cx = 0.75_f32;
        let cy = 0.75_f32;
        let r = 0.35_f32;
        let items = [
            CullItemGpu {
                plane_offset: 0,
                plane_count_0: 4,
                bounds_min_xy: [-1.0, -1.0],
                bounds_max_xy: [0.0, 0.0],
                depth_min: 10.0,
                depth_max: 50.0,
                ..CullItemGpu::default()
            },
            CullItemGpu {
                bounds_min_xy: [cx - r, cy - r],
                bounds_max_xy: [cx + r, cy + r],
                depth_min: 80.0,
                depth_max: 140.0,
                conic_a: -1.0,
                conic_b: -1.0,
                conic_c: 0.0,
                conic_d: 2.0 * cx,
                conic_e: 2.0 * cy,
                conic_f: r * r - cx * cx - cy * cy,
                conic_enabled: 1.0,
                ..CullItemGpu::default()
            },
        ];
        // Planes `dot(xy, p) + z >= 0` for x >= -1, x <= 0, y >= -1, y <= 0.
        let planes = [
            [1.0_f32, 0.0, 1.0, 0.0],
            [-1.0_f32, 0.0, 0.0, 0.0],
            [0.0_f32, 1.0, 1.0, 0.0],
            [0.0_f32, -1.0, 0.0, 0.0],
        ];
        let items_buf = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("test-cull-items"),
                contents: bytemuck::cast_slice(&items),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let planes_buf = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("test-cull-planes"),
                contents: bytemuck::cast_slice(&planes),
                usage: wgpu::BufferUsages::STORAGE,
            });

        let mk_buf = |label, bytes, usage| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage_src = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let read_dst = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
        let (tile_bytes, depth_bytes) = (16 * 4, 32 * 4);
        let tile_out = mk_buf("test-tile-out", tile_bytes, storage_src);
        let depth_out = mk_buf("test-depth-out", depth_bytes, storage_src);
        let tile_read = mk_buf("test-tile-read", tile_bytes, read_dst);
        let depth_read = mk_buf("test-depth-read", depth_bytes, read_dst);

        let cat = [
            CullCategoryGpu {
                out_base_word: 0,
                words_per_entry: 1,
                item_start: 0,
                item_end: 2,
            },
            CullCategoryGpu::default(),
            CullCategoryGpu::default(),
        ];
        let tile_params = TileCullParamsGpu {
            tile_count_x: 4,
            tile_count_y: 4,
            tile_step: [0.5, 0.5],
            tile_origin: [-0.75, -0.75],
            group_offsets: [0, 1, 1, 0],
            categories: cat,
            ..TileCullParamsGpu::default()
        };
        let depth_params = DepthBinCullParamsGpu {
            bin_count: 32,
            depth_step: 10.0,
            depth_pad: 0.0,
            depth_origin: 0.0,
            group_offsets: [0, 1, 1, 0],
            categories: cat,
        };

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        cull.encode_tile_cull(
            &gpu.device,
            &mut encoder,
            &tile_params,
            &items_buf,
            &planes_buf,
            &tile_out,
            1,
        );
        cull.encode_depthbin_cull(
            &gpu.device,
            &mut encoder,
            &depth_params,
            &items_buf,
            &depth_out,
            1,
        );
        encoder.copy_buffer_to_buffer(&tile_out, 0, &tile_read, 0, tile_bytes as u64);
        encoder.copy_buffer_to_buffer(&depth_out, 0, &depth_read, 0, depth_bytes as u64);
        gpu.queue.submit(Some(encoder.finish()));

        let read_u32 = |buf: &wgpu::Buffer| -> Vec<u32> {
            let slice = buf.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
            rx.recv().expect("map recv").expect("map ok");
            let view = slice.get_mapped_range().expect("mapped range");
            let data: Vec<u32> = bytemuck::cast_slice(&view).to_vec();
            drop(view);
            buf.unmap();
            data
        };

        let tiles = read_u32(&tile_read);
        let bins = read_u32(&depth_read);
        // Tile (0,0) center (-0.75,-0.75) hits item 0; tile (3,3) center (0.75,0.75) hits item 1.
        assert_eq!(tiles[0], 0b11 & 0b01);
        assert_eq!(tiles[15], 0b10);
        // Depth bin 2 spans [20, 30] -> item 0; bin 10 spans [100, 110] -> item 1; bin 20 -> none.
        assert_eq!(bins[2], 0b01);
        assert_eq!(bins[10], 0b10);
        assert_eq!(bins[20], 0);
    }
}
