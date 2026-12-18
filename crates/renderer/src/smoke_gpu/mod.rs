//! Full CS2 32³ Voxel Volumetric Raymarched Smoke (`VolumetricSmokeSystem`).
//!
//! Renders up to 8 concurrent 32³ volumetric smoke clouds packed into a padded 3D GPU atlas
//! (`34 × 34 × (34 * 8)` RGBA8), perturbed by CS2's 128³ 3D Worley-Perlin turbulence volume
//! and jittered along the ray with the game's 2D blue noise. Supports:
//! - Direct demo `smoke_field` RLE voxel keyframes OR procedural 32³ flood-fill expansion.
//! - CT cool-slate vs T warm-beige dye tinting, smooth bloom-in, and dissipation lifecycle.
//! - Decompiled CS2 HE blast cavities (179/239/250u core/feather/influence, 3.85s re-close) and bullet ray tunnels (20u radius, 1.0s re-close; see `types.rs`).
//! - Half-resolution volumetric raymarch (`smoke_ray.wgsl`) + depth-aware bilateral resolve
//!   and premultiplied HDR composite (`smoke_resolve.wgsl`).
//! - Shadow-caster sphere export (`active_shadow_spheres`) for `shadows_gpu`.

mod clouds;
mod deferred;
mod depth_mask;
mod lighting;
mod lpv_pick;
mod mboit;
mod particle_shadows;
mod pipeline;
mod procedural;
mod queries;
mod render;
mod types;
mod water_depth;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_csm;
#[cfg(test)]
mod tests_lpv;
#[cfg(test)]
mod tests_mixed;
#[cfg(test)]
mod tests_occlusion;

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use glam::Vec3;
use vibe_cs_source_assets::NativeActorProbes;

use types::{
    CachedSlotVoxels, CpuCloudSlot, DEFAULT_BULLET_RECLOSE_SEC, HalfResTargets,
    SMOKE_BULLET_RADIUS, SmokeCloudGpu,
};

pub(crate) use clouds::{SmokeVoxelFields, SmokeVoxelRuns};
pub use deferred::{DeferredParticleShadows, ParticleShadowBuffer, ParticleShadowParams};
pub use depth_mask::{
    SmokeDepthLevel, SmokeDepthMaskPass, SmokeDepthParams, SmokeVolumeDepthParams,
};
pub use lighting::{bake_smoke_light, f16_to_f32, f32_to_f16};
pub use mboit::{MboitBuffers, MboitFinal, MboitSystem, MixedDepth, MixedFilter, MixedStage};
pub use particle_shadows::{ParticleShadowInputs, ParticleShadowSystem};
pub use procedural::{generate_procedural_smoke_voxels, smoke_lifecycle_opacity};
pub use types::{
    DEFAULT_HE_RECLOSE_SEC, MAX_SMOKE_BLAST_HOLES, MAX_SMOKE_BULLET_TUNNELS, MAX_SMOKE_CLOUDS,
    MAX_SMOKE_POINT_LIGHTS, SMOKE_CELL_SIZE, SMOKE_FIELD_TUNNEL_SYNC_SEC, SMOKE_GRID_EDGE,
    SMOKE_HE_CORE_RADIUS, SMOKE_HE_FEATHER_RADIUS, SMOKE_HE_INFLUENCE_RADIUS,
    SMOKE_HE_RESIDUAL_DENSITY, SMOKE_SLOT_EDGE, SMOKE_SPAN, SmokeBlastHole, SmokeBloomSlot,
    SmokeBulletTunnel, SmokeCloudInput, SmokeRenderParams, SmokeShadowSphere, SmokeTeam,
    SmokeVoxelRun, SmokeVoxelSnapshot, decode_smoke_field_cells, he_cavity_keep,
};
pub use water_depth::{SmokeWaterDepthParams, SmokeWaterDepthPass};

/// Complete CS2 32³ volumetric smoke raymarching and bilateral resolve GPU subsystem.
pub struct VolumetricSmokeSystem {
    ray_pipeline: wgpu::RenderPipeline,
    resolve_pipeline: wgpu::RenderPipeline,
    ray_bgl: wgpu::BindGroupLayout,
    resolve_bgl: wgpu::BindGroupLayout,

    frame_uniform_buf: wgpu::Buffer,
    scene_uniform_buf: wgpu::Buffer,
    resolve_uniform_buf: wgpu::Buffer,

    atlas_tex: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    light_atlas_tex: wgpu::Texture,
    light_atlas_view: wgpu::TextureView,
    blue_noise: wgpu::TextureView,
    _noise_3d_tex: wgpu::Texture,
    noise_3d_view: wgpu::TextureView,
    noise_3d_dims: [u32; 3],
    linear_clamp: wgpu::Sampler,
    linear_repeat: wgpu::Sampler,

    targets: Option<HalfResTargets>,
    active_clouds: Vec<CpuCloudSlot>,
    blast_holes: Vec<SmokeBlastHole>,
    bullet_tunnels: Vec<SmokeBulletTunnel>,
    frame_index: u32,
    /// Reusable staging buffer for one padded `34×34×34×4` density slot upload.
    slot_staging: Vec<u8>,
    /// Reusable staging buffer for one padded `34×34×34×4` RGBA16F light probe slot upload.
    light_slot_staging: Vec<u16>,
    /// Map 6-face actor probes used to bake per-cloud 32³ irradiance + sun visibility fields.
    actor_probes: Option<Arc<NativeActorProbes>>,
    /// LRU cache of baked 32³ RGBA16F smoke light fields keyed by quantized Source center.
    light_field_cache: HashMap<[i32; 3], Vec<u16>>,
    light_field_order: VecDeque<[i32; 3]>,
    /// Last uploaded light-field center key per atlas slot to avoid redundant GPU uploads.
    uploaded_light_keys: [Option<[i32; 3]>; MAX_SMOKE_CLOUDS],
    /// Dirty-tracked per-slot voxel grids & sparse runs keyed by `(cloud_id, voxel_key)`.
    slot_voxels: [Option<CachedSlotVoxels>; MAX_SMOKE_CLOUDS],
    /// Diagnostic count of actual 3D voxel atlas GPU uploads performed.
    atlas_upload_count: u64,
    /// Cached GPU cloud records updated on `update_clouds`.
    gpu_clouds: [SmokeCloudGpu; MAX_SMOKE_CLOUDS],
    gpu_cloud_count: u32,
}

impl std::fmt::Debug for VolumetricSmokeSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolumetricSmokeSystem")
            .field("active_clouds", &self.active_clouds.len())
            .field("blast_holes", &self.blast_holes.len())
            .field("bullet_tunnels", &self.bullet_tunnels.len())
            .field("frame_index", &self.frame_index)
            .finish_non_exhaustive()
    }
}

impl VolumetricSmokeSystem {
    /// Half-resolution premultiplied HDR+alpha smoke buffer for temporal upscaler reactive masks,
    /// `None` when no smoke clouds are active this frame.
    #[must_use]
    pub fn active_color_view(&self) -> Option<&wgpu::TextureView> {
        if self.gpu_cloud_count == 0 {
            return None;
        }
        self.targets.as_ref().map(|t| &t.color_view)
    }

    /// Scene, exit and entry view depths plus integrated opacity. Keep the
    /// previous viewport allocation hidden while no cloud is active.
    pub(crate) fn active_moments(&self) -> Option<&wgpu::TextureView> {
        if self.gpu_cloud_count == 0 {
            return None;
        }
        self.targets.as_ref().map(|t| &t.moments_view)
    }

    pub(crate) fn blue_noise_view(&self) -> Option<&wgpu::TextureView> {
        (self.blue_noise.texture().width() > 1).then_some(&self.blue_noise)
    }

    /// Shared 128³ Worley-Perlin 3D noise texture view (also sampled by CS2 ground fire field).
    #[must_use]
    pub fn noise_3d_view(&self) -> &wgpu::TextureView {
        &self.noise_3d_view
    }

    /// Padded 3D smoke voxel density atlas view (`34 × 34 × (34 * 8)` RGBA8), shared with
    /// `GroundFireSystem` for smoke-occluded fire bloom transmission (`968dc392:fireBloomSmoke.ts`).
    #[must_use]
    pub fn atlas_view(&self) -> &wgpu::TextureView {
        &self.atlas_view
    }

    /// Total number of 3D voxel atlas GPU texture uploads performed since creation (diagnostics/tests).
    #[must_use]
    pub const fn atlas_upload_count(&self) -> u64 {
        self.atlas_upload_count
    }

    /// Dimensions of the active 3D Worley-Perlin turbulence noise volume (`[w, h, d]`).
    #[must_use]
    pub fn noise_3d_dims(&self) -> [u32; 3] {
        self.noise_3d_dims
    }

    /// Sets the map's 6-face light probe volumes (`968dc392:smokeLightProbe.ts`) so each active
    /// smoke cloud bakes a per-voxel 32³ RGBA16F irradiance + sun visibility field.
    pub fn set_actor_probes(&mut self, probes: Option<&Arc<NativeActorProbes>>) {
        self.actor_probes = probes.map(Arc::clone);
        self.light_field_cache.clear();
        self.light_field_order.clear();
        self.uploaded_light_keys = [None; MAX_SMOKE_CLOUDS];
    }

    /// Adds a CS2 HE blast cavity at `position_world` (179u core / 239u feather / 250u
    /// influence, 0% open-air residual, 3.85 s recovery). The trail keeps the 5 most recent blasts.
    pub fn add_he_blast_hole(&mut self, position_world: Vec3) {
        if self.blast_holes.len() >= MAX_SMOKE_BLAST_HOLES {
            self.blast_holes.remove(0);
        }
        self.blast_holes.push(SmokeBlastHole::new(position_world));
    }

    /// Adds a temporary cylindrical bullet ray tunnel through volumetric smoke (defaults to
    /// CS2 `SMOKE_BULLET_RADIUS = 20.0` and `DEFAULT_BULLET_RECLOSE_SEC = 1.0` when `<= 0.0`).
    pub fn add_bullet_tunnel(
        &mut self,
        start_world: Vec3,
        end_world: Vec3,
        radius: f32,
        duration_sec: f32,
    ) {
        if (end_world - start_world).length_squared() < 1.0 {
            return;
        }
        if self.bullet_tunnels.len() >= MAX_SMOKE_BULLET_TUNNELS {
            self.bullet_tunnels.remove(0);
        }
        self.bullet_tunnels.push(SmokeBulletTunnel {
            start_world,
            end_world,
            radius: if radius > 0.0 {
                radius
            } else {
                SMOKE_BULLET_RADIUS
            },
            age_sec: 0.0,
            duration_sec: if duration_sec > 0.0 {
                duration_sec
            } else {
                DEFAULT_BULLET_RECLOSE_SEC
            },
        });
    }

    /// Advances active HE blast holes and bullet tunnels by `dt_sec`, pruning expired cavities.
    pub fn step_holes(&mut self, dt_sec: f32) {
        let dt = dt_sec.max(0.0);
        for hole in &mut self.blast_holes {
            hole.age_sec += dt;
        }
        self.blast_holes.retain(SmokeBlastHole::in_shader_window);

        for tunnel in &mut self.bullet_tunnels {
            tunnel.age_sec += dt;
        }
        self.bullet_tunnels
            .retain(|t| t.age_sec >= 0.0 && t.age_sec < t.duration_sec);
    }

    /// Clears all active blast holes and bullet tunnels (e.g. on round reset or backward seek).
    pub fn clear_holes(&mut self) {
        self.blast_holes.clear();
        self.bullet_tunnels.clear();
    }

    /// Active HE blast holes currently carving smoke.
    #[must_use]
    pub fn blast_holes(&self) -> &[SmokeBlastHole] {
        &self.blast_holes
    }

    /// Active bullet ray tunnels currently carving smoke.
    #[must_use]
    pub fn bullet_tunnels(&self) -> &[SmokeBulletTunnel] {
        &self.bullet_tunnels
    }

    /// Whether any volumetric smoke clouds are currently active.
    #[must_use]
    pub fn has_active_smoke(&self) -> bool {
        self.gpu_cloud_count > 0
    }

    /// Number of active smoke clouds currently uploaded.
    #[must_use]
    pub fn active_cloud_count(&self) -> usize {
        self.active_clouds.len()
    }

    /// Padded, Z-stacked density slots for the coverage and depth passes.
    pub fn density_atlas(&self) -> &wgpu::TextureView {
        &self.atlas_view
    }
}

fn surface(
    device: &wgpu::Device,
    label: &str,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: usage | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn uniform(device: &wgpu::Device, value: &impl bytemuck::Pod) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("smoke-view-params"),
        contents: bytemuck::bytes_of(value),
        usage: wgpu::BufferUsages::UNIFORM,
    })
}

fn inputs(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    entries: &[(u32, wgpu::BindingResource<'_>)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = entries
        .iter()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: resource.clone(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("smoke-inputs"),
        layout,
        entries: &entries,
    })
}

fn fullscreen(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    vertex: &str,
    fragment: &str,
    colors: &[wgpu::TextureFormat],
    depth: bool,
) -> wgpu::RenderPipeline {
    let targets: Vec<_> = colors.iter().map(|&f| Some(f.into())).collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: None,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: depth.then_some(wgpu::DepthStencilState {
            format: crate::pipelines::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn draw(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
    colors: &[&wgpu::TextureView],
    depth: Option<&wgpu::TextureView>,
) {
    let attachments: Vec<_> = colors
        .iter()
        .map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })
        })
        .collect();
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &attachments,
        depth_stencil_attachment: depth.map(|view| wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}
