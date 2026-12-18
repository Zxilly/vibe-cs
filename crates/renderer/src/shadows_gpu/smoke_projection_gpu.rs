//! GPU smoke sun-shadow tile projection: one fullscreen draw per `48 x 48` `Rg8Unorm` atlas layer
//! runs `shaders/smoke_shadow_project.wgsl` (the `968dc392:smokeSunShadows.ts::projectVoxels`
//! voxel DDA) against an uncarved `32^3` (core, expanded) density slice, carving HE blast cavities
//! and bullet tunnels per voxel on the GPU.

use glam::Vec3;

use crate::smoke_gpu::{
    SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SmokeBlastHole, SmokeBulletTunnel, SmokeVoxelRun,
};

use super::{
    MAX_SMOKE_SHADOW_CASTERS, SMOKE_SHADOW_TILE_EDGE, SmokeVoxelShadowProjection,
    smoke_cavities::{fill_smoke_voxel_grid, fit_smoke_shadow_bounds},
};

const MAX_GPU_SMOKE_BLASTS: usize = 5;
const MAX_GPU_SMOKE_TUNNELS: usize = 32;
const VOXELS: usize = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
const SMOKE_PROJ_VERTICAL_SUN_DOT_THRESHOLD: f32 = 0.99;

/// Orthonormal Source-space `(u, v)` projection basis perpendicular to the sun direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeShadowBasis {
    pub u: Vec3,
    pub v: Vec3,
}

/// Builds the orthonormal Source-space basis perpendicular to unit `sun_src`
/// matching `968dc392:smokeSunShadows.ts::SmokeSunShadows::setSun`.
#[must_use]
pub fn build_smoke_shadow_basis(sun_src: Vec3) -> SmokeShadowBasis {
    let sun = sun_src.normalize_or_zero();
    let vertical = sun.z.abs() > SMOKE_PROJ_VERTICAL_SUN_DOT_THRESHOLD;
    let ref_axis = if vertical { Vec3::X } else { Vec3::Z };
    let u = ref_axis.cross(sun).normalize();
    let v = sun.cross(u).normalize();
    SmokeShadowBasis { u, v }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LayerUniforms {
    u: [f32; 4],
    v: [f32; 4],
    sun: [f32; 4],
    origin: [f32; 4],
    bmin: [f32; 4],
    bmax: [f32; 4],
    tile: [f32; 4],
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CavityUniforms {
    blasts: [[f32; 4]; MAX_GPU_SMOKE_BLASTS],
    tunnel_a: [[f32; 4]; MAX_GPU_SMOKE_TUNNELS],
    tunnel_b: [[f32; 4]; MAX_GPU_SMOKE_TUNNELS],
    counts: [u32; 4],
}

pub(super) struct SmokeShadowProjector {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
    density_tex: wgpu::Texture,
    layer_bufs: Vec<wgpu::Buffer>,
    cavity_buf: wgpu::Buffer,
    bind_groups: Vec<wgpu::BindGroup>,
    layer_views: Vec<wgpu::TextureView>,
    core_grid: Vec<f32>,
    expanded_grid: Vec<f32>,
    density_bytes: Vec<u8>,
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

impl SmokeShadowProjector {
    pub(super) fn new(device: &wgpu::Device, atlas: &wgpu::Texture) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke_shadow_project"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/smoke_shadow_project.wgsl").into(),
            ),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smoke_shadow_project_bgl"),
            entries: &[
                uniform_entry(0),
                uniform_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smoke_shadow_project_layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smoke_shadow_project_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rg8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let edge = SMOKE_GRID_EDGE as u32;
        let density_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke_shadow_density_3d"),
            size: wgpu::Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: edge * MAX_SMOKE_SHADOW_CASTERS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let density_view = density_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let cavity_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke_shadow_cavities"),
            size: std::mem::size_of::<CavityUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut layer_bufs = Vec::with_capacity(MAX_SMOKE_SHADOW_CASTERS);
        let mut bind_groups = Vec::with_capacity(MAX_SMOKE_SHADOW_CASTERS);
        let mut layer_views = Vec::with_capacity(MAX_SMOKE_SHADOW_CASTERS);
        for layer in 0..MAX_SMOKE_SHADOW_CASTERS {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke_shadow_layer_uniforms"),
                size: std::mem::size_of::<LayerUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            bind_groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("smoke_shadow_project_bg"),
                layout: &bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: cavity_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&density_view),
                    },
                ],
            }));
            layer_bufs.push(buf);
            layer_views.push(atlas.create_view(&wgpu::TextureViewDescriptor {
                label: Some("smoke_shadow_atlas_layer"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer as u32,
                array_layer_count: Some(1),
                ..Default::default()
            }));
        }
        Self {
            device: device.clone(),
            pipeline,
            density_tex,
            layer_bufs,
            cavity_buf,
            bind_groups,
            layer_views,
            core_grid: vec![0.0; VOXELS],
            expanded_grid: vec![0.0; VOXELS],
            density_bytes: vec![0; VOXELS * 2],
        }
    }

    /// Uploads the active HE blast cavities and bullet tunnels shared by every projected layer.
    pub(super) fn upload_cavities(
        &self,
        queue: &wgpu::Queue,
        blast_holes: &[SmokeBlastHole],
        bullet_tunnels: &[SmokeBulletTunnel],
    ) {
        let mut cav: CavityUniforms = bytemuck::Zeroable::zeroed();
        let blasts = blast_holes.len().min(MAX_GPU_SMOKE_BLASTS);
        for (dst, hole) in cav.blasts.iter_mut().zip(blast_holes) {
            let p = hole.position_world;
            *dst = [p.x, p.y, p.z, hole.carve_strength()];
        }
        let tunnels = bullet_tunnels.len().min(MAX_GPU_SMOKE_TUNNELS);
        for (i, tunnel) in bullet_tunnels.iter().take(tunnels).enumerate() {
            let (a, b) = (tunnel.start_world, tunnel.end_world);
            cav.tunnel_a[i] = [a.x, a.y, a.z, tunnel.radius];
            cav.tunnel_b[i] = [b.x, b.y, b.z, tunnel.carve_strength()];
        }
        cav.counts = [blasts as u32, tunnels as u32, 0, 0];
        queue.write_buffer(&self.cavity_buf, 0, bytemuck::bytes_of(&cav));
    }

    /// Projects one caster into atlas `layer` on the GPU and returns its light-space bounds.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn project_layer(
        &mut self,
        queue: &wgpu::Queue,
        layer: usize,
        origin_source: [f32; 3],
        core_runs: &[SmokeVoxelRun],
        expanded_runs: &[SmokeVoxelRun],
        basis: [Vec3; 3],
        carve: bool,
    ) -> Option<SmokeVoxelShadowProjection> {
        let mut bounds = fit_smoke_shadow_bounds(core_runs, basis)?;
        let tile_edge = SMOKE_SHADOW_TILE_EDGE as usize;
        let du = (bounds.maximum[0] - bounds.minimum[0]) / (tile_edge - 2) as f32;
        let dv = (bounds.maximum[1] - bounds.minimum[1]) / (tile_edge - 2) as f32;
        let start_depth = bounds.minimum[2];
        let depth_span = (bounds.maximum[2] - start_depth).max(1e-4);
        if du <= 1e-6 || dv <= 1e-6 {
            return None;
        }
        bounds.minimum[0] -= du;
        bounds.minimum[1] -= dv;

        fill_smoke_voxel_grid(&mut self.core_grid, core_runs);
        fill_smoke_voxel_grid(&mut self.expanded_grid, expanded_runs);
        for (i, px) in self
            .density_bytes
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .enumerate()
        {
            px[0] = self.core_grid[i].round().clamp(0.0, 255.0) as u8;
            px[1] = self.expanded_grid[i].round().clamp(0.0, 255.0) as u8;
        }
        let edge = SMOKE_GRID_EDGE as u32;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.density_tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: edge * layer as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &self.density_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(edge * 2),
                rows_per_image: Some(edge),
            },
            wgpu::Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: edge,
            },
        );
        let [u, v, sun] = basis;
        let o = origin_source;
        let uniforms = LayerUniforms {
            u: [u.x, u.y, u.z, 0.0],
            v: [v.x, v.y, v.z, 0.0],
            sun: [sun.x, sun.y, sun.z, 0.0],
            origin: [o[0], o[1], o[2], layer as f32],
            bmin: [bounds.min_x, bounds.min_y, bounds.min_z, start_depth],
            bmax: [bounds.max_x, bounds.max_y, bounds.max_z, depth_span],
            tile: [bounds.minimum[0], bounds.minimum[1], du, dv],
            flags: [if carve { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.layer_bufs[layer], 0, bytemuck::bytes_of(&uniforms));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smoke_shadow_project"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke_shadow_project_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.layer_views[layer],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_groups[layer], &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit(Some(encoder.finish()));

        Some(SmokeVoxelShadowProjection {
            minimum: [
                bounds.minimum[0] * SMOKE_CELL_SIZE,
                bounds.minimum[1] * SMOKE_CELL_SIZE,
                bounds.minimum[2] * SMOKE_CELL_SIZE,
            ],
            inverse_span: [
                1.0 / (du * tile_edge as f32 * SMOKE_CELL_SIZE),
                1.0 / (dv * tile_edge as f32 * SMOKE_CELL_SIZE),
                1.0 / (depth_span * SMOKE_CELL_SIZE),
            ],
            shadow_density: bounds.shadow_density,
        })
    }
}
