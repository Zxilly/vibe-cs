use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeAmbient, NativeWind};
use wgpu::util::DeviceExt;

use crate::{camera::source_dir_to_world, gpu::GpuContext};

use super::{
    AmbientParticleUniforms, MapFullPipelines, build_ambient_particle_data, sample_map_wind,
    ambient_particle_styles::AMBIENT_MASK_EDGE,
};

/// GPU instanced ambient map particle emitters (rain streaks, waterfall foam/spray, rising steam,
/// blowing dust/sand, leaves, sparks, insects) built from [`NativeAmbient::emitters`].
pub struct GpuAmbientParticles {
    pub instance_buf: wgpu::Buffer,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub wind: Option<NativeWind>,
    pub wind_dir_world: Vec3,
    particle_count: u32,
    emitter_count: usize,
    mask_layer_count: u32,
}

impl std::fmt::Debug for GpuAmbientParticles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuAmbientParticles")
            .field("particle_count", &self.particle_count)
            .field("emitter_count", &self.emitter_count)
            .field("mask_layer_count", &self.mask_layer_count)
            .finish_non_exhaustive()
    }
}

impl GpuAmbientParticles {
    /// Uploads all active ambient particle emitters and sprite mask layers from [`NativeAmbient`].
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        ambient: &NativeAmbient,
    ) -> Option<Self> {
        let cpu = build_ambient_particle_data(ambient)?;
        let device = &gpu.device;
        let queue = &gpu.queue;

        let instance_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-particles-instances-ssbo"),
            contents: bytemuck::cast_slice(&cpu.instances),
            usage: wgpu::BufferUsages::STORAGE,
        });

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-particles-ubo"),
            contents: bytemuck::bytes_of(&AmbientParticleUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let mask_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ambient-particles-masks"),
            size: wgpu::Extent3d {
                width: AMBIENT_MASK_EDGE,
                height: AMBIENT_MASK_EDGE,
                depth_or_array_layers: cpu.mask_layers.max(1),
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let layer_bytes = (AMBIENT_MASK_EDGE * AMBIENT_MASK_EDGE) as usize;
        for layer in 0..cpu.mask_layers {
            let start = layer as usize * layer_bytes;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &mask_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: layer },
                    aspect: wgpu::TextureAspect::All,
                },
                &cpu.mask_bytes[start..start + layer_bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(AMBIENT_MASK_EDGE),
                    rows_per_image: Some(AMBIENT_MASK_EDGE),
                },
                wgpu::Extent3d {
                    width: AMBIENT_MASK_EDGE,
                    height: AMBIENT_MASK_EDGE,
                    depth_or_array_layers: 1,
                },
            );
        }
        let mask_view = mask_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ambient-particles-masks-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let mask_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ambient-particles-mask-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ambient-particles-bg"),
            layout: &pipelines.ambient_particle_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: instance_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&mask_sampler),
                },
            ],
        });

        let wind_dir_world = ambient
            .wind
            .map_or(Vec3::ZERO, |w| source_dir_to_world(w.direction));

        Some(Self {
            instance_buf,
            uniform_buf,
            bind_group,
            wind: ambient.wind,
            wind_dir_world,
            particle_count: cpu.instances.len() as u32,
            emitter_count: cpu.active_emitter_count,
            mask_layer_count: cpu.mask_layers,
        })
    }

    /// Updates camera matrices, wind gust speed, and transport time for the current frame.
    pub fn update_camera_and_time(
        &self,
        queue: &wgpu::Queue,
        view: Mat4,
        proj: Mat4,
        time_sec: f32,
    ) {
        let safe_time = if time_sec.is_finite() { time_sec } else { 0.0 };
        let wind_speed = sample_map_wind(self.wind.as_ref(), safe_time);
        let u = AmbientParticleUniforms {
            view: view.to_cols_array_2d(),
            proj: proj.to_cols_array_2d(),
            wind_dir_spd: [
                self.wind_dir_world.x,
                self.wind_dir_world.y,
                self.wind_dir_world.z,
                wind_speed,
            ],
            time_pad: [safe_time, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
    }

    /// Issues the instanced ambient particle draw into an active HDR render pass.
    pub fn render<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        pipelines: &'a MapFullPipelines,
        samples: u32,
    ) {
        if self.particle_count == 0 {
            return;
        }
        let variant = pipelines.variant(samples);
        pass.set_pipeline(&variant.ambient_particles);
        pass.set_bind_group(3, &self.bind_group, &[]);
        pass.draw(0..6, 0..self.particle_count);
    }

    pub const fn particle_count(&self) -> u32 {
        self.particle_count
    }

    pub const fn emitter_count(&self) -> usize {
        self.emitter_count
    }

    pub const fn mask_layer_count(&self) -> u32 {
        self.mask_layer_count
    }
}
