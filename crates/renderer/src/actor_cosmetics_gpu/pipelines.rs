//! Actor PBR and viewmodel self-shadow wgpu bind-group layouts and render pipeline variants.

use std::collections::HashMap;

use vibe_cs_source_assets::{NativeAlphaMode, NativeBrdfLut, NativeLocalIbl};

use crate::{actor_probes_gpu::create_actor_probes_bgl, gpu::GpuContext, pipelines::DEPTH_FORMAT};

use super::{ActorIblResources, ActorPbrVariant, ActorVertexFull, GpuCosmeticDraw};
/// Complete bind-group layouts and precompiled pipelines for `shaders/actor_pbr.wgsl`.
pub struct ActorPbrPipelines {
    pub frame_bgl: wgpu::BindGroupLayout,
    pub probes_bgl: wgpu::BindGroupLayout,
    /// `@group(1)`: shared map lighting layout (fog, local lights, cookies, actor probes 9-14).
    pub lighting_bgl: wgpu::BindGroupLayout,
    pub material_bgl: wgpu::BindGroupLayout,
    pub shadow_depth_double: wgpu::RenderPipeline,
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
    /// Compiles `shaders/actor_pbr.wgsl` + `SHADOW_SAMPLE_WGSL` and builds all actor & viewmodel
    /// self-shadow pipelines.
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
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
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
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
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
            label: Some("actor-pbr-shadow-pl"),
            bind_group_layouts: &[Some(&frame_bgl)],
            immediate_size: 0,
        });

        let shadow_depth_double = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("actor-pbr-shadow-depth"),
            layout: Some(&depth_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_depth_only"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(ActorVertexFull::LAYOUT)],
            },
            fragment: None,
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: gpu.pipeline_cache.as_ref(),
        });

        let active_ibl = ActorIblResources::fallback(device, &gpu.queue);

        Self {
            frame_bgl,
            probes_bgl,
            lighting_bgl,
            material_bgl,
            shadow_depth_double,
            active_ibl,
            shader,
            pipeline_layout,
            depth_pl,
            variants: HashMap::new(),
        }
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
