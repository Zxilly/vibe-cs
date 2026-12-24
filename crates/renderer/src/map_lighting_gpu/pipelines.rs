use std::collections::HashMap;

use crate::gpu::GpuContext;

// 鈹€鈹€ Precompiled Full Map / Sky Effects / Ambient Rope Pipelines 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

/// Precompiled `map_full.wgsl` + `sky.wgsl` pipelines for a specific MSAA sample count.
#[derive(Debug)]
pub struct MapFullSampledPipelines {
    pub depth_prepass_front: wgpu::RenderPipeline,
    pub depth_prepass_double: wgpu::RenderPipeline,
    pub depth_prepass_cutout_front: wgpu::RenderPipeline,
    pub depth_prepass_cutout_double: wgpu::RenderPipeline,
    pub opaque_front: wgpu::RenderPipeline,
    pub opaque_double: wgpu::RenderPipeline,
    pub opaque_front_prepassed: wgpu::RenderPipeline,
    pub opaque_double_prepassed: wgpu::RenderPipeline,
    pub cutout_front: wgpu::RenderPipeline,
    pub cutout_double: wgpu::RenderPipeline,
    pub cutout_a2c_front: wgpu::RenderPipeline,
    pub cutout_a2c_double: wgpu::RenderPipeline,
    pub blend: wgpu::RenderPipeline,
    pub additive: wgpu::RenderPipeline,
    pub multiply: wgpu::RenderPipeline,
    pub mod2x: wgpu::RenderPipeline,
    pub water: wgpu::RenderPipeline,
    pub glass: wgpu::RenderPipeline,
    pub overlay: MapFullColorPipelines,
    pub sky_effect_translucent: wgpu::RenderPipeline,
    pub sky_effect_additive: wgpu::RenderPipeline,
    pub sky_effect_translucent_no_depth: wgpu::RenderPipeline,
    pub sky_effect_additive_no_depth: wgpu::RenderPipeline,
    pub ambient_ropes: wgpu::RenderPipeline,
    pub ambient_particles: wgpu::RenderPipeline,
    pub(super) ambient_glow: super::ambient_spritecard::SpritecardVariant,
}

#[derive(Debug)]
pub struct MapFullColorPipelines {
    pub opaque_front: wgpu::RenderPipeline,
    pub opaque_double: wgpu::RenderPipeline,
    pub cutout_front: wgpu::RenderPipeline,
    pub cutout_double: wgpu::RenderPipeline,
    pub cutout_a2c_front: wgpu::RenderPipeline,
    pub cutout_a2c_double: wgpu::RenderPipeline,
    pub blend: wgpu::RenderPipeline,
    pub additive: wgpu::RenderPipeline,
    pub multiply: wgpu::RenderPipeline,
    pub mod2x: wgpu::RenderPipeline,
    pub water: wgpu::RenderPipeline,
    pub glass: wgpu::RenderPipeline,
}

/// Complete bind-group layouts and MSAA-keyed render pipelines for full Source 2 map rendering.
pub struct MapFullPipelines {
    pub frame_bgl: wgpu::BindGroupLayout,
    pub material_bgl: wgpu::BindGroupLayout,
    pub depth_material_bgl: wgpu::BindGroupLayout,
    pub lighting_bgl: wgpu::BindGroupLayout,
    pub sky_effect_bgl: wgpu::BindGroupLayout,
    pub rope_bgl: wgpu::BindGroupLayout,
    pub ambient_particle_bgl: wgpu::BindGroupLayout,

    pub(super) map_full_shader: wgpu::ShaderModule,
    pub(super) sky_shader: wgpu::ShaderModule,
    pub(super) rope_shader: wgpu::ShaderModule,
    pub(super) map_full_pl: wgpu::PipelineLayout,
    pub(super) map_depth_pl: wgpu::PipelineLayout,
    pub(super) sky_effect_pl: wgpu::PipelineLayout,
    pub(super) rope_pl: wgpu::PipelineLayout,
    pub(super) ambient_particle_pl: wgpu::PipelineLayout,
    pub(super) spritecard: super::ambient_spritecard::SpritecardPipelines,

    pub(super) variants: HashMap<u32, MapFullSampledPipelines>,
}

impl std::fmt::Debug for MapFullPipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapFullPipelines")
            .field(
                "compiled_sample_counts",
                &self.variants.keys().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl MapFullPipelines {
    pub fn new(gpu: &GpuContext, shadow_bgl: &wgpu::BindGroupLayout) -> Self {
        let mut pipelines = Self::new_uncompiled(gpu, shadow_bgl);
        pipelines.ensure_variant(gpu, gpu.sample_count);
        pipelines
    }

    /// Builds shaders, bind-group and pipeline layouts only; MSAA variants compile on demand.
    pub(crate) fn new_uncompiled(gpu: &GpuContext, shadow_bgl: &wgpu::BindGroupLayout) -> Self {
        let device = &gpu.device;

        let map_full_src = format!(
            "{}\n{}",
            include_str!("../shaders/map_full.wgsl"),
            crate::shadows_gpu::SHADOW_SAMPLE_WGSL
        );
        let map_full_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("map-full-uber-shader"),
            source: wgpu::ShaderSource::Wgsl(map_full_src.into()),
        });
        let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky-effects-ropes-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/sky.wgsl").into()),
        });
        let rope_src = super::prop_shader(include_str!("../shaders/rope.wgsl"));
        let rope_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ambient-ropes-cables-shader"),
            source: wgpu::ShaderSource::Wgsl(rope_src.into()),
        });

        let ubo = |binding: u32, vis: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let tex2d =
            |binding: u32, vis: wgpu::ShaderStages, filterable: bool| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: vis,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            };
        let tex_cube = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding: u32, vis: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };

        // Group 0: Frame + Lightmaps + Sky + Opaque Scene Copy
        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map-full-frame-bgl"),
            entries: &[
                ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                tex2d(1, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(2, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(3, wgpu::ShaderStages::FRAGMENT, true),
                tex_cube(4),
                tex2d(5, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(6, wgpu::ShaderStages::FRAGMENT, true),
                sampler_entry(7, wgpu::ShaderStages::VERTEX_FRAGMENT),
                sampler_entry(8, wgpu::ShaderStages::FRAGMENT),
                tex2d(9, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });

        // Both the full and depth-only vertex paths evaluate foliage wind.
        let foliage = wgpu::BindGroupLayoutEntry {
            binding: 14,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            count: None,
        };
        let depth_material_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("map-depth-mat-bgl"),
                entries: &[
                    ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                    tex2d(1, wgpu::ShaderStages::FRAGMENT, true),
                    foliage,
                ],
            });

        // Group 1: Extended material used by the colour passes.
        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map-full-mat-bgl"),
            entries: &[
                ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                tex2d(1, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(2, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(3, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(4, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(5, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(6, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(7, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(8, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(9, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(10, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(11, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(12, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(13, wgpu::ShaderStages::FRAGMENT, true),
                foliage,
                tex2d(15, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(16, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(17, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(18, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(19, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(20, wgpu::ShaderStages::FRAGMENT, true),
            ],
        });

        // Group 2: Local IBL + Baked Local Lights + Fog + Wet Weather
        let lighting_bgl = super::lighting_layout::create_map_lighting_bgl(device);

        let map_depth_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("map-depth-pl"),
            bind_group_layouts: &[
                Some(&frame_bgl),
                Some(&depth_material_bgl),
                Some(&lighting_bgl),
            ],
            immediate_size: 0,
        });
        let map_full_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("map-full-pl"),
            bind_group_layouts: &[
                Some(&frame_bgl),
                Some(&material_bgl),
                Some(&lighting_bgl),
                Some(shadow_bgl),
            ],
            immediate_size: 0,
        });

        // Sky Effects BGL (at @group(1) in sky.wgsl; @group(0) is unused by vs_sky_effect/fs_sky_effect)
        let sky_effect_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky-effect-bgl"),
            entries: &[
                ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                tex2d(1, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(2, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(3, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(4, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(5, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(6, wgpu::ShaderStages::FRAGMENT, false),
                sampler_entry(7, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let sky_effect_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky-effect-pl"),
            bind_group_layouts: &[None, Some(&sky_effect_bgl)],
            immediate_size: 0,
        });

        // Ambient Ropes BGL (at @group(2) in rope.wgsl, CSM/SAO shadow group at @group(3)); `@group(1)` is the map lighting group so
        // `fs_rope` evaluates gradient + cubemap fog exactly like `map_full.wgsl::eval_map_fog`.
        let rope_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ambient-rope-bgl"),
            entries: &[ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT)],
        });
        let rope_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ambient-rope-pl"),
            bind_group_layouts: &[None, Some(&lighting_bgl), Some(&rope_bgl), Some(shadow_bgl)],
            immediate_size: 0,
        });

        // Ambient Map Particle Emitters BGL (at @group(3) in sky.wgsl)
        let ambient_particle_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ambient-particle-bgl"),
                entries: &[
                    ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    sampler_entry(3, wgpu::ShaderStages::FRAGMENT),
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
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
        let ambient_particle_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ambient-particle-pl"),
            bind_group_layouts: &[None, None, None, Some(&ambient_particle_bgl)],
            immediate_size: 0,
        });

        Self {
            frame_bgl,
            material_bgl,
            depth_material_bgl,
            lighting_bgl,
            sky_effect_bgl,
            rope_bgl,
            ambient_particle_bgl,
            map_full_shader,
            sky_shader,
            rope_shader,
            map_full_pl,
            map_depth_pl,
            sky_effect_pl,
            rope_pl,
            ambient_particle_pl,
            spritecard: super::ambient_spritecard::SpritecardPipelines::new(device),
            variants: HashMap::new(),
        }
    }
}
