//! GPU upload and sampling support for Source 2 6-direction actor light probe volumes
//! (`NativeActorProbes`: 6-face RGB9_E5/RGBA16F irradiance 3D atlas, R8 sun visibility 3D atlas,
//! probe box metadata storage buffer, and coarse `NativeActorLightingGrid`).

mod atlas;
mod eval;
#[cfg(test)]
mod tests;

use bytemuck::{Pod, Zeroable};
use vibe_cs_source_assets::{NativeActorProbes, NativeProbeVolume};
use wgpu::util::DeviceExt;

use crate::gpu::GpuContext;

use self::atlas::{
    create_placeholder_volume_textures, pack_probe_volumes, upload_cube_3d, upload_lighting_grid,
    upload_r8_3d,
};

pub use self::eval::{decode_rgb9e5, encode_rgb9e5, evaluate_probes_cpu};

// `ProbeBoxGpu` is mirrored by `actor_pbr.wgsl` and `map_full.wgsl` as six `vec4<f32>`.
const _: () = assert!(std::mem::size_of::<ProbeBoxGpu>() == 96);

/// Source units over which a probe volume fades into the volume around it along its local X/Y/Z
/// (`env_light_probe_volume` `edge_fade_dists`, `map_render::probes::Volume::fade`). Packed into the
/// `.w` lanes of [`ProbeBoxGpu`]; `0` keeps a hard edge.
#[must_use]
pub(super) fn probe_edge_fade_dists(volume: &NativeProbeVolume) -> [f32; 3] {
    volume
        .edge_fade_dists
        .map(|d| if d.is_finite() { d.max(0.0) } else { 0.0 })
}

pub(super) const CUBE_FACE_COUNT: usize = 6;
pub(super) const CUBE_GRID_COLS: u32 = 3;
pub(super) const CUBE_GRID_ROWS: u32 = 2;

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
    /// Absolute box extents along local X/Y/Z in Source units; `.w` = `edge_fade_dists[0]`.
    pub extents: [f32; 4],
    /// Atlas texel offset `[x, y, z, edge_fade_dists[1]]` inside one face slab of the 3D probe atlas.
    pub atlas_offset: [f32; 4],
    /// Volume cell dimensions `[nx, ny, nz, edge_fade_dists[2]]` in texels.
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

/// WGSL helper snippet matching [`create_actor_probes_bgl`] at `@group(1)`.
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

@group(1) @binding(0) var<uniform> probe_params: ActorProbeUniforms;
@group(1) @binding(1) var<storage, read> probe_boxes: array<ProbeBoxGpu>;
@group(1) @binding(2) var probe_cube: texture_3d<f32>;
@group(1) @binding(3) var probe_sun: texture_3d<f32>;
@group(1) @binding(4) var probe_grid: texture_3d<f32>;
@group(1) @binding(5) var probe_sampler: sampler;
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
    pub(crate) uniform_buf: wgpu::Buffer,
    pub(crate) boxes_buf: wgpu::Buffer,
    pub(crate) cube_view: wgpu::TextureView,
    pub(crate) sun_view: wgpu::TextureView,
    pub(crate) grid_view: wgpu::TextureView,
    _cube_tex: wgpu::Texture,
    _sun_tex: wgpu::Texture,
    _grid_tex: wgpu::Texture,
    pub(crate) sampler: wgpu::Sampler,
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
            // Probe volumes and the BRDF LUT sample explicit level zero.
            // The cables cubemaps use fractional LOD (g_sTrilinearClamp/Wrap).
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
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
                    let origin_proj =
                        row[0] * vol.origin[0] + row[1] * vol.origin[1] + row[2] * vol.origin[2];
                    axis_rows[axis] = [
                        row[0] / extent,
                        row[1] / extent,
                        row[2] / extent,
                        -(min_scaled + origin_proj) / extent,
                    ];
                    extents[axis] = extent.abs();
                }
                let fade = probe_edge_fade_dists(vol);
                extents[3] = fade[0];

                boxes[placement.index] = ProbeBoxGpu {
                    axis_row0: axis_rows[0],
                    axis_row1: axis_rows[1],
                    axis_row2: axis_rows[2],
                    extents,
                    atlas_offset: [
                        placement.x as f32,
                        placement.y as f32,
                        placement.z as f32,
                        fade[1],
                    ],
                    dimensions: [nx as f32, ny as f32, nz as f32, fade[2]],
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
            let cube_tex =
                upload_cube_3d(device, queue, cube_format, cube_w, cube_h, d, &cube_words);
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
            uniform_buf,
            boxes_buf,
            cube_view,
            sun_view,
            grid_view,
            _cube_tex: cube_tex,
            _sun_tex: sun_tex,
            _grid_tex: grid_tex,
            sampler,
        }
    }
}
