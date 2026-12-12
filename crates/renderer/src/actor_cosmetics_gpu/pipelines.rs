//! Actor PBR bind-group layouts and render pipeline variants.

use std::collections::HashMap;

use vibe_cs_source_assets::{NativeAlphaMode, NativeBrdfLut, NativeLocalIbl};

use crate::{actor_probes_gpu::create_actor_probes_bgl, gpu::GpuContext};

use super::{ActorIblResources, ActorPbrVariant, GpuCosmeticDraw};
/// Complete bind-group layouts and precompiled pipelines for `shaders/actor_pbr.wgsl`.
pub struct ActorPbrPipelines {
    pub frame_bgl: wgpu::BindGroupLayout,
    pub probes_bgl: wgpu::BindGroupLayout,
    /// `@group(1)`: shared map lighting layout (fog, local lights, cookies, actor probes 9-14).
    pub lighting_bgl: wgpu::BindGroupLayout,
    pub material_bgl: wgpu::BindGroupLayout,
    pub(super) eye_mirror_sampler: wgpu::Sampler,
    pub(super) sss_mask_sampler: wgpu::Sampler,
    active_ibl: ActorIblResources,
    pub(super) shader: wgpu::ShaderModule,
    pub(super) pipeline_layout: wgpu::PipelineLayout,
    pub(super) depth_pl: wgpu::PipelineLayout,
    variants: HashMap<u32, ActorPbrVariant>,
}

impl std::fmt::Debug for ActorPbrPipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActorPbrPipelines")
            .field("variants", &self.variants.len())
            .finish_non_exhaustive()
    }
}

impl ActorPbrPipelines {
    /// Compiles the actor and viewmodel color and depth pipelines.
    pub fn new(gpu: &GpuContext, shadow_bgl: &wgpu::BindGroupLayout) -> Self {
        let mut set = Self::new_uncompiled(gpu, shadow_bgl);
        set.ensure_variant(gpu, gpu.sample_count);
        set
    }

    /// Builds the shader, layouts and IBL fallbacks only; MSAA variants compile on demand.
    pub(crate) fn new_uncompiled(gpu: &GpuContext, shadow_bgl: &wgpu::BindGroupLayout) -> Self {
        let device = &gpu.device;
        let shader_src = format!(
            "{}\n{}",
            include_str!("../shaders/actor_pbr.wgsl"),
            crate::shadows_gpu::SHADOW_SAMPLE_WGSL
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("actor-pbr-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let tex2d = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let tex2d_arr = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };

        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-pbr-frame-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let probes_bgl = create_actor_probes_bgl(device);
        let lighting_bgl = crate::map_lighting_gpu::create_map_lighting_bgl(device);

        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-pbr-mat-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex2d(1),
                tex2d(2),
                tex2d(3),
                tex2d(4),
                tex2d(5),
                tex2d(6),
                tex2d(7),
                tex2d(8),
                tex2d(9),
                tex2d_arr(10),
                tex2d_arr(11),
                wgpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex2d(13), // brdf_lut (Rg16Float)
                tex2d(14), // ibl_atlas (Rgb9e5Ufloat)
                wgpu::BindGroupLayoutEntry {
                    binding: 15,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                }, // ibl_grid (Rg32Uint 3D)
                wgpu::BindGroupLayoutEntry {
                    binding: 16,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }, // ibl_probe_indices
                wgpu::BindGroupLayoutEntry {
                    binding: 17,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }, // ibl_probes
                tex2d(18), // self_illum_mask (`g_tSelfIllumMask`, SrgbRead(true))
                tex2d(19), // detail (`g_tDetail`, sampled encoded like the world path)
                wgpu::BindGroupLayoutEntry {
                    binding: 20,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 21,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("actor-pbr-pl"),
            bind_group_layouts: &[
                Some(&frame_bgl),
                Some(&lighting_bgl),
                Some(&material_bgl),
                Some(shadow_bgl),
            ],
            immediate_size: 0,
        });

        let depth_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("actor-pbr-depth-pl"),
            bind_group_layouts: &[Some(&frame_bgl)],
            immediate_size: 0,
        });

        let active_ibl = ActorIblResources::fallback(device, &gpu.queue);
        let eye_mirror_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-eye-mirror-aniso"),
            address_mode_u: wgpu::AddressMode::MirrorRepeat,
            address_mode_v: wgpu::AddressMode::MirrorRepeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let sss_mask_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-sss-mask-trilinear-wrap"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        Self {
            frame_bgl,
            probes_bgl,
            lighting_bgl,
            material_bgl,
            eye_mirror_sampler,
            sss_mask_sampler,
            active_ibl,
            shader,
            pipeline_layout,
            depth_pl,
            variants: HashMap::new(),
        }
    }

    pub(crate) fn create_frame_bg(
        &self,
        device: &wgpu::Device,
        frame_buf: &wgpu::Buffer,
        sky_cube: &wgpu::TextureView,
        samp_repeat: &wgpu::Sampler,
        samp_clamp: &wgpu::Sampler,
        bones_buf: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("actor-pbr-frame-bg"),
            layout: &self.frame_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(sky_cube),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(samp_repeat),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(samp_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: bones_buf.as_entire_binding(),
                },
            ],
        })
    }

    /// Returns the active map BRDF LUT + local parallax IBL resources (or 1脳1 fallbacks).
    #[must_use]
    pub fn active_ibl(&self) -> &ActorIblResources {
        &self.active_ibl
    }

    /// Uploads and activates a loaded map's split-sum BRDF LUT and local parallax IBL probes
    /// for all subsequent [`GpuCosmeticModel::upload`] and [`GpuCosmeticModel::rebind_ibl`] calls.
    pub fn set_map_ibl(
        &mut self,
        gpu: &GpuContext,
        local_ibl: Option<&NativeLocalIbl>,
        environment_brdf: Option<&NativeBrdfLut>,
        sky_max_lod: f32,
    ) {
        self.active_ibl = ActorIblResources::upload(
            &gpu.device,
            &gpu.queue,
            local_ibl,
            environment_brdf,
            sky_max_lod,
        );
    }

    /// Resets actor IBL bindings back to 1脳1 fallback resources (e.g. when unloading a map).
    pub fn clear_map_ibl(&mut self, gpu: &GpuContext) {
        self.active_ibl = ActorIblResources::fallback(&gpu.device, &gpu.queue);
    }

    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        let resolved = gpu.resolve_sample_count(samples);
        if let Some(variant) = self.compile_variant_if_missing(gpu, resolved) {
            self.insert_variant(resolved, variant);
        }
    }

    /// Compiles the variant for an already-resolved sample count unless it already exists.
    pub(crate) fn compile_variant_if_missing(
        &self,
        gpu: &GpuContext,
        resolved: u32,
    ) -> Option<ActorPbrVariant> {
        (!self.variants.contains_key(&resolved)).then(|| self.compile_variant(gpu, resolved))
    }

    pub(crate) fn insert_variant(&mut self, resolved: u32, variant: ActorPbrVariant) {
        self.variants.insert(resolved, variant);
    }

    #[must_use]
    pub fn variant(&self, samples: u32) -> &ActorPbrVariant {
        self.variants
            .get(&samples)
            .or_else(|| self.variants.values().next())
            .expect("at least one ActorPbrVariant compiled")
    }

    /// Selects the exact pipeline for a draw's blend mode, two-sided flag, and left-hand mirror.
    #[must_use]
    pub fn select_pipeline(
        &self,
        samples: u32,
        draw: &GpuCosmeticDraw,
        left_handed: bool,
    ) -> &wgpu::RenderPipeline {
        let v = self.variant(samples);
        if draw.additive {
            if draw.two_sided {
                &v.additive_double
            } else if left_handed {
                &v.additive_left_hand
            } else {
                &v.additive_front
            }
        } else if draw.alpha_mode == NativeAlphaMode::Blend {
            if draw.two_sided {
                &v.blend_double
            } else if left_handed {
                &v.blend_left_hand
            } else {
                &v.blend_front
            }
        } else if draw.two_sided {
            &v.opaque_double
        } else if left_handed {
            &v.opaque_left_hand
        } else {
            &v.opaque_front
        }
    }
}
