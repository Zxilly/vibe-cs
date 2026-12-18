use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeAmbient, NativeWind};
use wgpu::util::DeviceExt;

use crate::{camera::source_dir_to_world, decals_gpu::upload_native_texture_2d, gpu::GpuContext};

use super::{
    AmbientParticleCpuData, AmbientParticleInstance, AmbientParticleUniforms, MapFullPipelines,
    ambient_particle_styles::AMBIENT_MASK_EDGE,
    ambient_spritecard::{GlowBatch, Trails},
    build_ambient_particle_data, sample_map_wind,
};

/// GPU instanced ambient map particle emitters (rain trails, waterfall foam/spray, rising steam,
/// blowing dust/sand, leaves, sparks, insects) built from [`NativeAmbient::emitters`].
pub struct GpuAmbientParticles {
    pub uniform_buf: wgpu::Buffer,
    sprites: Option<ProfileSprites>,
    glow: Vec<GlowBatch>,
    effects_bloom: Vec<GlowBatch>,
    trails: Trails,
    pub wind: Option<NativeWind>,
    pub wind_dir_world: Vec3,
}

#[derive(Debug)]
struct ProfileSprites {
    batches: Vec<SpriteBatch>,
    particle_count: u32,
    emitter_count: usize,
    mask_layer_count: u32,
}

#[derive(Debug)]
struct SpriteBatch {
    bind_group: wgpu::BindGroup,
    count: u32,
}

impl std::fmt::Debug for GpuAmbientParticles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuAmbientParticles")
            .field("particle_count", &self.particle_count())
            .field("emitter_count", &self.emitter_count())
            .field("mask_layer_count", &self.mask_layer_count())
            .field("glow_batches", &self.glow.len())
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
        if ambient.emitters.is_empty() {
            return None;
        }
        let uniform_buf = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ambient-particles-ubo"),
                contents: bytemuck::bytes_of(&AmbientParticleUniforms::zeroed()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let (effects_bloom, glow): (Vec<_>, Vec<_>) =
            GlowBatch::upload(gpu, &pipelines.spritecard, ambient, &uniform_buf)
                .into_iter()
                .partition(|batch| batch.effects_bloom);
        let sprites = build_ambient_particle_data(ambient)
            .map(|cpu| ProfileSprites::upload(gpu, pipelines, &uniform_buf, &cpu, ambient));
        let trails = Trails::upload(gpu, &pipelines.spritecard, ambient, &uniform_buf);
        if sprites.is_none() && glow.is_empty() && effects_bloom.is_empty() && trails.is_empty() {
            return None;
        }
        Some(Self {
            uniform_buf,
            sprites,
            glow,
            effects_bloom,
            trails,
            wind: ambient.wind,
            wind_dir_world: ambient
                .wind
                .map_or(Vec3::ZERO, |wind| source_dir_to_world(wind.direction)),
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
        self.trails.update(queue, safe_time);
    }

    /// Issues the instanced ambient particle draw into an active HDR render pass.
    pub fn render(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &MapFullPipelines,
        samples: u32,
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
    ) {
        let variant = pipelines.variant(samples);
        if let Some(sprites) = &self.sprites {
            pass.set_pipeline(&variant.ambient_particles);
            for batch in &sprites.batches {
                pass.set_bind_group(3, &batch.bind_group, &[]);
                pass.draw(0..6, 0..batch.count);
            }
        }
        variant.ambient_glow.render(
            device,
            pass,
            depth,
            [1.0, 1.0, 0.0, 0.0],
            (&self.glow, &self.trails),
            false,
        );
    }

    pub(crate) fn has_effects_bloom(&self) -> bool {
        !self.effects_bloom.is_empty() || self.trails.has_pass(true)
    }

    pub(crate) fn render_effects_bloom(
        &self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &MapFullPipelines,
        samples: u32,
        depth: &wgpu::TextureView,
        bloom_to_scene: [f32; 4],
    ) {
        pipelines.variant(samples).ambient_glow.render(
            device,
            pass,
            depth,
            bloom_to_scene,
            (&self.effects_bloom, &self.trails),
            true,
        );
    }

    pub fn particle_count(&self) -> u32 {
        self.sprites
            .as_ref()
            .map_or(0, |sprites| sprites.particle_count)
            + self.trails.particle_count()
    }

    pub fn emitter_count(&self) -> usize {
        self.sprites
            .as_ref()
            .map_or(0, |sprites| sprites.emitter_count)
            + self.trails.emitter_count
    }

    pub fn mask_layer_count(&self) -> u32 {
        self.sprites
            .as_ref()
            .map_or(0, |sprites| sprites.mask_layer_count)
    }
}

impl ProfileSprites {
    fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        uniform_buf: &wgpu::Buffer,
        cpu: &AmbientParticleCpuData,
        ambient: &NativeAmbient,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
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
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer,
                    },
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

        let empty_atlas = mask_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            array_layer_count: Some(1),
            ..Default::default()
        });
        let build_batch = |instances: &[AmbientParticleInstance],
                           atlas: &wgpu::TextureView,
                           frames: &[[f32; 4]]| {
            let storage = |label, contents| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: wgpu::BufferUsages::STORAGE,
                })
            };
            let instance_buf = storage(
                "ambient-particles-instances",
                bytemuck::cast_slice(instances),
            );
            let sprite_frames = storage("ambient-particle-frames", bytemuck::cast_slice(frames));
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
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(atlas),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: sprite_frames.as_entire_binding(),
                    },
                ],
            });
            SpriteBatch {
                bind_group,
                count: instances.len() as u32,
            }
        };
        let mut batches = Vec::new();
        if !cpu.instances.is_empty() {
            batches.push(build_batch(&cpu.instances, &empty_atlas, &[[0.0; 4]; 4]));
        }
        for (path, instances) in &cpu.sheet_instances {
            if let Some(sheet) = ambient.spritecards.get(path)
                && let Some(sequence) = sheet.sequences.iter().find(|sequence| sequence.id == 0)
                && let Some(atlas) = upload_native_texture_2d(
                    device,
                    queue,
                    &sheet.texture,
                    !sheet.texture.linear,
                    gpu.has_bc_compression,
                )
            {
                let mut frames = vec![[sequence.total_time, 0.0, 0.0, 0.0]];
                for frame in &sequence.frames {
                    frames.extend([
                        frame.cropped,
                        frame.uncropped,
                        [frame.duration, 0.0, 0.0, 0.0],
                    ]);
                }
                batches.push(build_batch(instances, &atlas, &frames));
            }
        }

        Self {
            particle_count: batches.iter().map(|batch| batch.count).sum(),
            batches,
            emitter_count: cpu.active_emitter_count,
            mask_layer_count: cpu.mask_layers,
        }
    }
}
