//! GPU upload and sampling support for Source 2 6-direction actor light probe volumes
//! (`NativeActorProbes`: 6-face RGB9_E5/RGBA16F irradiance 3D atlas, R8 sun visibility 3D atlas,
//! probe box metadata storage buffer, and coarse `NativeActorLightingGrid`).

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use vibe_cs_source_assets::{NativeActorLightingGrid, NativeActorProbes, NativeProbeVolume};
use wgpu::util::DeviceExt;

use crate::gpu::GpuContext;

const CUBE_FACE_COUNT: usize = 6;
const CUBE_GRID_COLS: u32 = 3;
const CUBE_GRID_ROWS: u32 = 2;

/// Packed GPU metadata for one oriented Source 2 light probe box (96 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ProbeBoxGpu {
    /// World-to-unit-box row 0 (`dot(vec4(source_pos, 1.0), axis_row0)` -> box u in `[0, 1]`).
    pub axis_row0: [f32; 4],
    /// World-to-unit-box row 1 (`dot(vec4(source_pos, 1.0), axis_row1)` -> box v in `[0, 1]`).
    pub axis_row1: [f32; 4],
    /// World-to-unit-box row 2 (`dot(vec4(source_pos, 1.0), axis_row2)` -> box w in `[0, 1]`).
    pub axis_row2: [f32; 4],
    /// Absolute box extents along local X/Y/Z in Source units (`.w` unused).
    pub extents: [f32; 4],
    /// Atlas texel offset `[x, y, z, 0]` inside one face slab of the 3D probe atlas.
    pub atlas_offset: [f32; 4],
    /// Volume cell dimensions `[nx, ny, nz, 0]` in texels.
    pub dimensions: [f32; 4],
}

/// Uniform parameters for 6-direction actor light probes and coarse fallback lighting grid.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ActorProbeUniforms {
    /// `[face_width, face_height, face_depth, box_count]`.
    pub face_size_and_count: [f32; 4],
    /// `[grid_origin.x, grid_origin.y, grid_origin.z, has_grid (0 or 1)]` in Source coordinates.
    pub grid_origin_has_grid: [f32; 4],
    /// `[1 / (dx * step), 1 / (dy * step), 1 / (dz * step), 0]`.
    pub grid_inv_size: [f32; 4],
    /// `[0.5 / dx, 0.5 / dy, 0.5 / dz, 0]`.
    pub grid_half_texel: [f32; 4],
}

/// WGSL helper snippet matching [`create_actor_probes_bgl`] at `@group(2)`.
pub const WGSL_ACTOR_PROBE_BINDINGS: &str = r"
struct ProbeBoxGpu {
    axis_row0: vec4<f32>,
    axis_row1: vec4<f32>,
    axis_row2: vec4<f32>,
    extents: vec4<f32>,
    atlas_offset: vec4<f32>,
    dimensions: vec4<f32>,
};

struct ActorProbeUniforms {
    face_size_and_count: vec4<f32>,
    grid_origin_has_grid: vec4<f32>,
    grid_inv_size: vec4<f32>,
    grid_half_texel: vec4<f32>,
};

@group(2) @binding(0) var<uniform> probe_params: ActorProbeUniforms;
@group(2) @binding(1) var<storage, read> probe_boxes: array<ProbeBoxGpu>;
@group(2) @binding(2) var probe_cube: texture_3d<f32>;
@group(2) @binding(3) var probe_sun: texture_3d<f32>;
@group(2) @binding(4) var probe_grid: texture_3d<f32>;
@group(2) @binding(5) var probe_sampler: sampler;
";

/// Creates the shared `@group(2)` bind-group layout for 6-direction actor light probes.
pub fn create_actor_probes_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let tex3d = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        count: None,
    };

    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("actor-probes-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            tex3d(2),
            tex3d(3),
            tex3d(4),
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// GPU-resident Source 2 6-direction light probe atlas and coarse actor lighting grid.
pub struct ActorProbesGpu {
    pub bind_group: wgpu::BindGroup,
    pub uniforms: ActorProbeUniforms,
    pub box_count: u32,
    pub has_grid: bool,
    pub atlas_face_dims: [u32; 3],
    pub cube_format: wgpu::TextureFormat,
    _uniform_buf: wgpu::Buffer,
    _boxes_buf: wgpu::Buffer,
    _cube_tex: wgpu::Texture,
    _sun_tex: wgpu::Texture,
    _grid_tex: wgpu::Texture,
    _sampler: wgpu::Sampler,
}

impl std::fmt::Debug for ActorProbesGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActorProbesGpu")
            .field("box_count", &self.box_count)
            .field("has_grid", &self.has_grid)
            .field("atlas_face_dims", &self.atlas_face_dims)
            .field("cube_format", &self.cube_format)
            .finish_non_exhaustive()
    }
}

impl ActorProbesGpu {
    /// Creates an empty placeholder probe set (falls back to neutral ambient + full sun in WGSL).
    pub fn empty(gpu: &GpuContext, bgl: &wgpu::BindGroupLayout) -> Self {
        Self::upload(gpu, bgl, &NativeActorProbes::default())
    }

    /// Packs and uploads [`NativeActorProbes`] directly onto the native `wgpu` device.
    pub fn upload(
        gpu: &GpuContext,
        bgl: &wgpu::BindGroupLayout,
        probes: &NativeActorProbes,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;

        let supports_rgb9e5 = gpu
            .adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgb9e5Ufloat)
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE);
        let cube_format = if supports_rgb9e5 {
            wgpu::TextureFormat::Rgb9e5Ufloat
        } else {
            wgpu::TextureFormat::Rgba16Float
        };

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-probes-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let valid_volumes: Vec<&NativeProbeVolume> = probes
            .volumes
            .iter()
            .filter(|v| {
                let [nx, ny, nz] = v.dimensions;
                nx > 0
                    && ny > 0
                    && nz > 0
                    && v.irradiance_rgb9e5.len()
                        >= (nx as usize) * (ny as usize) * (nz as usize) * CUBE_FACE_COUNT
                    && !v.sun.is_empty()
            })
            .collect();

        let (atlas_face_dims, box_data, cube_tex, sun_tex) = if valid_volumes.is_empty() {
            let dummy_box = ProbeBoxGpu::zeroed();
            let (cube_tex, sun_tex) =
                create_placeholder_volume_textures(device, queue, cube_format);
            ([1, 1, 1], vec![dummy_box], cube_tex, sun_tex)
        } else {
            let packed = pack_probe_volumes(&valid_volumes);
            let [w, h, d] = packed.size;
            let cells = (w as usize) * (h as usize) * (d as usize);
            let mut cube_words = vec![0u32; cells * CUBE_FACE_COUNT];
            let mut sun_bytes = vec![255u8; cells];
            let mut boxes = vec![ProbeBoxGpu::zeroed(); valid_volumes.len()];

            for placement in &packed.placements {
                let vol = placement.volume;
                let [nx, ny, nz] = vol.dimensions;
                let mut axis_rows = [[0.0f32; 4]; 3];
                let mut extents = [0.0f32; 4];
                for axis in 0..3 {
                    let row = vol.rows[axis];
                    let min_scaled = vol.mins[axis] * vol.scales[axis];
                    let raw_extent = (vol.maxs[axis] - vol.mins[axis]) * vol.scales[axis];
                    let extent = if raw_extent.abs() > 1e-6 {
                        raw_extent
                    } else if raw_extent < 0.0 {
                        -1e-6
                    } else {
                        1e-6
                    };
                    let origin_proj = row[0] * vol.origin[0]
                        + row[1] * vol.origin[1]
                        + row[2] * vol.origin[2];
                    axis_rows[axis] = [
                        row[0] / extent,
                        row[1] / extent,
                        row[2] / extent,
                        -(min_scaled + origin_proj) / extent,
                    ];
                    extents[axis] = extent.abs();
                }

                boxes[placement.index] = ProbeBoxGpu {
                    axis_row0: axis_rows[0],
                    axis_row1: axis_rows[1],
                    axis_row2: axis_rows[2],
                    extents,
                    atlas_offset: [
                        placement.x as f32,
                        placement.y as f32,
                        placement.z as f32,
                        0.0,
                    ],
                    dimensions: [nx as f32, ny as f32, nz as f32, 0.0],
                };

                let w_usize = w as usize;
                let h_usize = h as usize;
                let nx_usize = nx as usize;
                let ny_usize = ny as usize;
                let nz_usize = nz as usize;
                let px = placement.x as usize;
                let py = placement.y as usize;
                let pz = placement.z as usize;
                let is_const_sun = vol.sun.len() == 1;
                let const_sun = vol.sun[0];

                for k in 0..nz_usize {
                    for j in 0..ny_usize {
                        let row_dst = px + w_usize * (py + j + h_usize * (pz + k));
                        let from = nx_usize * (j + ny_usize * k);
                        if is_const_sun {
                            sun_bytes[row_dst..row_dst + nx_usize].fill(const_sun);
                        } else if from + nx_usize <= vol.sun.len() {
                            sun_bytes[row_dst..row_dst + nx_usize]
                                .copy_from_slice(&vol.sun[from..from + nx_usize]);
                        }
                        for face in 0..CUBE_FACE_COUNT {
                            let face_col = face % (CUBE_GRID_COLS as usize);
                            let face_row = usize::from(face >= CUBE_GRID_COLS as usize);
                            let dest = px
                                + face_col * w_usize
                                + (CUBE_GRID_COLS as usize)
                                    * w_usize
                                    * (py
                                        + j
                                        + (face_row + (CUBE_GRID_ROWS as usize) * (pz + k))
                                            * h_usize);
                            for i in 0..nx_usize {
                                cube_words[dest + i] =
                                    vol.irradiance_rgb9e5[(from + i) * CUBE_FACE_COUNT + face];
                            }
                        }
                    }
                }
            }

            let cube_w = w * CUBE_GRID_COLS;
            let cube_h = h * CUBE_GRID_ROWS;
            let cube_tex = upload_cube_3d(device, queue, cube_format, cube_w, cube_h, d, &cube_words);
            let sun_tex = upload_r8_3d(device, queue, w, h, d, &sun_bytes);
            ([w, h, d], boxes, cube_tex, sun_tex)
        };

        let box_count = valid_volumes.len() as u32;
        let (grid_tex, has_grid, grid_origin, grid_inv_size, grid_half_texel) =
            upload_lighting_grid(device, queue, probes.grid.as_ref());

        let uniforms = ActorProbeUniforms {
            face_size_and_count: [
                atlas_face_dims[0] as f32,
                atlas_face_dims[1] as f32,
                atlas_face_dims[2] as f32,
                box_count as f32,
            ],
            grid_origin_has_grid: [
                grid_origin[0],
                grid_origin[1],
                grid_origin[2],
                if has_grid { 1.0 } else { 0.0 },
            ],
            grid_inv_size: [grid_inv_size[0], grid_inv_size[1], grid_inv_size[2], 0.0],
            grid_half_texel: [
                grid_half_texel[0],
                grid_half_texel[1],
                grid_half_texel[2],
                0.0,
            ],
        };

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-probes-uniform"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let boxes_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-probes-boxes"),
            contents: bytemuck::cast_slice(&box_data),
            usage: wgpu::BufferUsages::STORAGE,
        });

        let cube_view = cube_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let sun_view = sun_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let grid_view = grid_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("actor-probes-bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: boxes_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&cube_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&sun_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&grid_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Self {
            bind_group,
            uniforms,
            box_count,
            has_grid,
            atlas_face_dims,
            cube_format,
            _uniform_buf: uniform_buf,
            _boxes_buf: boxes_buf,
            _cube_tex: cube_tex,
            _sun_tex: sun_tex,
            _grid_tex: grid_tex,
            _sampler: sampler,
        }
    }
}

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

/// CPU-side reference evaluation of 6-direction probe irradiance and sun visibility at a
/// renderer Y-up `world_pos` along `world_normal` (mirrors the WGSL shader math).
#[must_use]
pub fn evaluate_probes_cpu(
    probes: &NativeActorProbes,
    world_pos: Vec3,
    world_normal: Vec3,
) -> [f32; 4] {
    let src_p = Vec3::new(world_pos.x, -world_pos.z, world_pos.y);
    let src_n = Vec3::new(world_normal.x, -world_normal.z, world_normal.y).normalize_or_zero();

    if !probes.volumes.is_empty() {
        let mut best_idx = 0usize;
        let mut best_uv = Vec3::ZERO;
        let mut best_dist_sq = f32::MAX;
        for (i, vol) in probes.volumes.iter().enumerate() {
            let mut q = [0.0f32; 3];
            let mut ext = [0.0f32; 3];
            for axis in 0..3 {
                let row = vol.rows[axis];
                let min_s = vol.mins[axis] * vol.scales[axis];
                let extent = (vol.maxs[axis] - vol.mins[axis]) * vol.scales[axis];
                let safe_ext = if extent.abs() > 1e-6 { extent } else { 1e-6 };
                let proj = row[0] * (src_p.x - vol.origin[0])
                    + row[1] * (src_p.y - vol.origin[1])
                    + row[2] * (src_p.z - vol.origin[2]);
                q[axis] = (proj - min_s) / safe_ext;
                ext[axis] = safe_ext.abs();
            }
            let qv = Vec3::from_array(q);
            let clamped = qv.clamp(Vec3::ZERO, Vec3::ONE);
            let outside = (qv - clamped) * Vec3::from_array(ext);
            let dist_sq = outside.length_squared();
            if dist_sq == 0.0 {
                best_idx = i;
                best_uv = qv;
                break;
            }
            if dist_sq < best_dist_sq {
                best_dist_sq = dist_sq;
                best_idx = i;
                best_uv = qv;
            }
        }

        let vol = &probes.volumes[best_idx];
        let [nx, ny, nz] = vol.dimensions;
        if nx > 0 && ny > 0 && nz > 0 {
            let ix = ((best_uv.x * nx as f32).floor() as i32).clamp(0, nx as i32 - 1) as usize;
            let iy = ((best_uv.y * ny as f32).floor() as i32).clamp(0, ny as i32 - 1) as usize;
            let iz = ((best_uv.z * nz as f32).floor() as i32).clamp(0, nz as i32 - 1) as usize;
            let cell = ix + (nx as usize) * (iy + (ny as usize) * iz);
            let base = cell * CUBE_FACE_COUNT;
            if base + CUBE_FACE_COUNT <= vol.irradiance_rgb9e5.len() {
                let fx = decode_rgb9e5(vol.irradiance_rgb9e5[base + usize::from(src_n.x < 0.0) * 3]);
                let fy =
                    decode_rgb9e5(vol.irradiance_rgb9e5[base + 1 + usize::from(src_n.y < 0.0) * 3]);
                let fz =
                    decode_rgb9e5(vol.irradiance_rgb9e5[base + 2 + usize::from(src_n.z < 0.0) * 3]);
                let nx2 = src_n.x * src_n.x;
                let ny2 = src_n.y * src_n.y;
                let nz2 = src_n.z * src_n.z;
                let irr = [
                    fx[0] * nx2 + fy[0] * ny2 + fz[0] * nz2,
                    fx[1] * nx2 + fy[1] * ny2 + fz[1] * nz2,
                    fx[2] * nx2 + fy[2] * ny2 + fz[2] * nz2,
                ];
                let sun_byte = if vol.sun.len() == 1 {
                    vol.sun[0]
                } else {
                    vol.sun.get(cell).copied().unwrap_or(255)
                };
                return [irr[0], irr[1], irr[2], f32::from(sun_byte) / 255.0];
            }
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

struct Placement<'a> {
    x: u32,
    y: u32,
    z: u32,
    index: usize,
    volume: &'a NativeProbeVolume,
}

struct PackedAtlas<'a> {
    size: [u32; 3],
    placements: Vec<Placement<'a>>,
}

fn pack_probe_volumes<'a>(volumes: &[&'a NativeProbeVolume]) -> PackedAtlas<'a> {
    let mut sorted: Vec<(usize, &'a NativeProbeVolume)> =
        volumes.iter().copied().enumerate().collect();
    sorted.sort_by(|a, b| {
        b.1.dimensions[2]
            .cmp(&a.1.dimensions[2])
            .then_with(|| b.1.dimensions[1].cmp(&a.1.dimensions[1]))
            .then_with(|| a.0.cmp(&b.0))
    });
    let max_w = volumes.iter().map(|v| v.dimensions[0]).max().unwrap_or(1);
    let max_h = volumes.iter().map(|v| v.dimensions[1]).max().unwrap_or(1);

    let mut best: Option<(u64, PackedAtlas<'a>)> = None;
    for cols in 1..=4u32 {
        for rows in 1..=4u32 {
            let mut x = 0u32;
            let mut y = 0u32;
            let mut z = 0u32;
            let mut shelf = 0u32;
            let mut layer = 0u32;
            let mut used_x = 0u32;
            let mut used_y = 0u32;
            let mut placements = Vec::with_capacity(sorted.len());

            for &(index, volume) in &sorted {
                let [nx, ny, nz] = volume.dimensions;
                if x + nx > max_w * cols {
                    x = 0;
                    y += shelf;
                    shelf = 0;
                }
                if y + ny > max_h * rows {
                    x = 0;
                    y = 0;
                    shelf = 0;
                    z += layer;
                    layer = 0;
                }
                placements.push(Placement {
                    x,
                    y,
                    z,
                    index,
                    volume,
                });
                x += nx;
                shelf = shelf.max(ny);
                layer = layer.max(nz);
                used_x = used_x.max(x);
                used_y = used_y.max(y + shelf);
            }
            let depth = (z + layer).max(1);
            let width = used_x.max(1);
            let height = used_y.max(1);
            let cells = u64::from(width) * u64::from(height) * u64::from(depth);
            if best.as_ref().is_none_or(|(best_cells, _)| cells < *best_cells) {
                best = Some((
                    cells,
                    PackedAtlas {
                        size: [width, height, depth],
                        placements,
                    },
                ));
            }
        }
    }

    best.expect("pack search grid is non-empty").1
}

fn create_placeholder_volume_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cube_format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::Texture) {
    let cube_tex = upload_cube_3d(
        device,
        queue,
        cube_format,
        CUBE_GRID_COLS,
        CUBE_GRID_ROWS,
        1,
        &[0u32; CUBE_FACE_COUNT],
    );
    let sun_tex = upload_r8_3d(device, queue, 1, 1, 1, &[255u8]);
    (cube_tex, sun_tex)
}

fn upload_cube_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    depth: u32,
    words: &[u32],
) -> wgpu::Texture {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-probe-cube-3d"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    if format == wgpu::TextureFormat::Rgb9e5Ufloat {
        queue.write_texture(
            tex.as_image_copy(),
            bytemuck::cast_slice(words),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: depth,
            },
        );
    } else {
        // Fallback: decode RGB9_E5 to IEEE-754 half-float RGBA16F.
        let mut halfs = Vec::with_capacity(words.len() * 4);
        let one_f16 = f32_to_f16(1.0);
        for &w in words {
            let [r, g, b] = decode_rgb9e5(w);
            halfs.push(f32_to_f16(r));
            halfs.push(f32_to_f16(g));
            halfs.push(f32_to_f16(b));
            halfs.push(one_f16);
        }
        queue.write_texture(
            tex.as_image_copy(),
            bytemuck::cast_slice(&halfs),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: depth,
            },
        );
    }

    tex
}

fn upload_r8_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    depth: u32,
    data: &[u8],
) -> wgpu::Texture {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-probe-sun-3d"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
    );
    tex
}

fn upload_lighting_grid(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    grid: Option<&NativeActorLightingGrid>,
) -> (wgpu::Texture, bool, [f32; 3], [f32; 3], [f32; 3]) {
    if let Some(g) = grid {
        let [dx, dy, dz] = g.dimensions;
        let expected = (dx as usize) * (dy as usize) * (dz as usize);
        if dx > 0 && dy > 0 && dz > 0 && g.step > 0.0 && g.data.len() >= expected {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("actor-probe-grid-3d"),
                size: wgpu::Extent3d {
                    width: dx,
                    height: dy,
                    depth_or_array_layers: dz,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                tex.as_image_copy(),
                bytemuck::cast_slice(&g.data[..expected]),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(dx * 4),
                    rows_per_image: Some(dy),
                },
                wgpu::Extent3d {
                    width: dx,
                    height: dy,
                    depth_or_array_layers: dz,
                },
            );
            let inv_size = [
                1.0 / (dx as f32 * g.step),
                1.0 / (dy as f32 * g.step),
                1.0 / (dz as f32 * g.step),
            ];
            let half_texel = [0.5 / dx as f32, 0.5 / dy as f32, 0.5 / dz as f32];
            return (tex, true, g.origin, inv_size, half_texel);
        }
    }

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-probe-grid-fallback"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &[90u8, 90, 90, 255],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    (tex, false, [0.0; 3], [0.0; 3], [0.5; 3])
}

fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x007f_ffff;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (mantissa | 0x0080_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    if exp >= 31 {
        return sign | 0x7c00;
    }
    sign | ((exp as u16) << 10) | ((mantissa + 0x1000) >> 13) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb9e5_roundtrip_preserves_hdr_irradiance() {
        for sample in [
            [0.0, 0.0, 0.0],
            [0.25, 0.5, 1.0],
            [2.5, 1.25, 0.125],
            [12.0, 4.0, 0.5],
        ] {
            let word = encode_rgb9e5(sample);
            let decoded = decode_rgb9e5(word);
            for axis in 0..3 {
                assert!(
                    (decoded[axis] - sample[axis]).abs() <= sample[axis].max(0.01) * 0.02,
                    "axis={axis} orig={} dec={}",
                    sample[axis],
                    decoded[axis]
                );
            }
        }
    }

    #[test]
    fn uploads_native_actor_probes_to_vulkan_and_evaluates_6_directions() {
        let gpu = GpuContext::new(None).expect("headless GPU context");
        let bgl = create_actor_probes_bgl(&gpu.device);

        // Build a 2x2x2 indoor probe volume where +Z (up) is warm ceiling light and -Z is dark floor.
        let mut words = Vec::with_capacity(8 * 6);
        for _ in 0..8 {
            words.push(encode_rgb9e5([0.2, 0.2, 0.2])); // +X
            words.push(encode_rgb9e5([0.2, 0.2, 0.2])); // +Y
            words.push(encode_rgb9e5([1.8, 1.4, 0.9])); // +Z (ceiling)
            words.push(encode_rgb9e5([0.1, 0.1, 0.1])); // -X
            words.push(encode_rgb9e5([0.1, 0.1, 0.1])); // -Y
            words.push(encode_rgb9e5([0.05, 0.05, 0.05])); // -Z (floor)
        }
        let probes = NativeActorProbes {
            volumes: vec![NativeProbeVolume {
                origin: [100.0, 200.0, 50.0],
                rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                scales: [1.0, 1.0, 1.0],
                mins: [-64.0, -64.0, -32.0],
                maxs: [64.0, 64.0, 32.0],
                dimensions: [2, 2, 2],
                irradiance_rgb9e5: words,
                sun_dimensions: [1, 1, 1],
                sun: vec![0], // Indoors: zero direct sun visibility.
            }],
            grid: Some(NativeActorLightingGrid {
                origin: [0.0, 0.0, 0.0],
                step: 64.0,
                dimensions: [2, 2, 2],
                data: vec![[128, 128, 128, 128]; 8],
            }),
        };

        let uploaded = ActorProbesGpu::upload(&gpu, &bgl, &probes);
        assert_eq!(uploaded.box_count, 1);
        assert!(uploaded.has_grid);
        assert_eq!(uploaded.atlas_face_dims, [2, 2, 2]);

        // Renderer Y-up point matching Source (100, 200, 50) is (100, 50, -200).
        let up_light = evaluate_probes_cpu(&probes, Vec3::new(100.0, 50.0, -200.0), Vec3::Y);
        let down_light = evaluate_probes_cpu(&probes, Vec3::new(100.0, 50.0, -200.0), Vec3::NEG_Y);
        assert!(up_light[0] > 1.5, "expected warm ceiling light, got {up_light:?}");
        assert!(down_light[0] < 0.1, "expected dark floor bounce, got {down_light:?}");
        assert_eq!(up_light[3], 0.0, "expected indoor zero sun visibility");
    }
}
