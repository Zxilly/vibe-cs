//! POV sniper scope, ironsight red-dot, and flashbang overlay GPU resource setup.

use bytemuck::{Pod, Zeroable};
use vibe_cs_source_assets::NativeUtilitySprites;
use wgpu::util::DeviceExt;

use crate::{gpu::GpuContext, map_gpu::upload_native_texture_2d};

use super::helpers::create_1x1_rgba;
// ---------------------------------------------------------------------------
// POV Optics & Flashbang Overlay Renderer (`shaders/pov_overlay.wgsl`)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PovOverlayUniforms {
    /// `[aperture_scale_x, aperture_scale_y, opacity, blur]`.
    pub scope_params: [f32; 4],
    /// `[line_blur_width, flash_alpha, screenshot_alpha, 0.0]`.
    pub extra_params: [f32; 4],
    /// `[dot_r, dot_g, dot_b, 0.0]`.
    pub dot_color: [f32; 4],
    /// `[low_hp, unused, underwater, unused]` screen-state intensities.
    pub screen_fx: [f32; 4],
    /// `[0.0, time_sec, 0.0, 0.0]`.
    pub screen_fx_extra: [f32; 4],
    /// `[look_sway_x, look_sway_y, 0.0, 0.0]` optic reticle parallax.
    pub optic_params: [f32; 4],
}

pub(super) struct SceneCopyTarget {
    pub(super) texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: wgpu::TextureFormat,
}

pub(super) struct FlashCaptureTarget {
    pub(super) texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: wgpu::TextureFormat,
    pub(super) onset_tick: f64,
    pub(super) view_id: Option<String>,
}

/// Full-screen post-tonemap POV overlay renderer for sniper scopes, AUG/SG553 red-dot sights,
/// and CS2 flashbang blind + captured afterimage compositing.
pub struct PovOverlayRenderer {
    pub(super) bgl: wgpu::BindGroupLayout,
    pub(super) sniper_pipeline: wgpu::RenderPipeline,
    pub(super) rifle_pipeline: wgpu::RenderPipeline,
    pub(super) flash_pipeline: wgpu::RenderPipeline,
    pub(super) screen_fx_pipeline: wgpu::RenderPipeline,
    /// Dedicated uniforms so the screen FX pass never races the scope / flash uniform writes.
    pub(super) screen_fx_buf: wgpu::Buffer,
    pub(super) uniform_buf: wgpu::Buffer,
    samp_clamp: wgpu::Sampler,
    scope_circle_view: wgpu::TextureView,
    scope_lens_view: wgpu::TextureView,
    scope_line_blur_view: wgpu::TextureView,
    pub(super) fallback_transparent: wgpu::TextureView,
    pub(super) scene_copy: Option<SceneCopyTarget>,
    pub(super) flash_capture: Option<FlashCaptureTarget>,
    pub(super) has_scope_sprites: bool,
}

impl std::fmt::Debug for PovOverlayRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PovOverlayRenderer")
            .field("has_scope_sprites", &self.has_scope_sprites)
            .field("has_flash_capture", &self.flash_capture.is_some())
            .finish_non_exhaustive()
    }
}

impl PovOverlayRenderer {
    /// Compiles `shaders/pov_overlay.wgsl` and creates sniper, rifle-sight, and flash pipelines.
    pub fn new(gpu: &GpuContext, target_format: wgpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pov-overlay-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/pov_overlay.wgsl").into()),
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

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pov-overlay-bgl"),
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
                tex2d(1),
                tex2d(2),
                tex2d(3),
                tex2d(4),
                tex2d(5),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pov-overlay-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let premult_blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        });

        let make_pipe = |label: &str, fs_entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs_entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: gpu.pipeline_cache.as_ref(),
            })
        };

        let sniper_pipeline = make_pipe("pov-sniper-scope", "fs_sniper_scope", premult_blend);
        let rifle_pipeline = make_pipe("pov-rifle-sight", "fs_rifle_sight", premult_blend);
        let flash_pipeline = make_pipe("pov-flash-overlay", "fs_flash_overlay", None);
        let screen_fx_pipeline = make_pipe("pov-screen-fx", "fs_screen_fx", None);

        let init = PovOverlayUniforms {
            scope_params: [1.0, 1.0, 0.0, 0.0],
            extra_params: [0.01, 0.0, 0.0, 0.0],
            optic_params: [0.0; 4],
            dot_color: [0.32, 1.0, 0.09, 1.0],
            screen_fx: [0.0; 4],
            screen_fx_extra: [0.0; 4],
        };
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pov-overlay-uniform"),
            contents: bytemuck::bytes_of(&init),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let screen_fx_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pov-screen-fx-uniform"),
            contents: bytemuck::bytes_of(&init),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let samp_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pov-overlay-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_transparent = create_1x1_rgba(device, queue, [0, 0, 0, 0]);

        Self {
            bgl,
            sniper_pipeline,
            rifle_pipeline,
            flash_pipeline,
            screen_fx_pipeline,
            screen_fx_buf,
            uniform_buf,
            samp_clamp,
            scope_circle_view: fallback_transparent.clone(),
            scope_lens_view: fallback_transparent.clone(),
            scope_line_blur_view: fallback_transparent.clone(),
            fallback_transparent,
            scene_copy: None,
            flash_capture: None,
            has_scope_sprites: false,
        }
    }

    /// Uploads CS2 HUD scope textures (`scope_circle`, `scope_lens`, `scope_line_blur`) from
    /// [`NativeUtilitySprites`].
    pub fn set_scope_sprites(&mut self, gpu: &GpuContext, sprites: &NativeUtilitySprites) {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let has_bc = gpu.has_bc_compression;
        if let Some(v) =
            upload_native_texture_2d(device, queue, &sprites.scope_circle, false, has_bc)
        {
            self.scope_circle_view = v;
        }
        if let Some(v) = upload_native_texture_2d(device, queue, &sprites.scope_lens, false, has_bc)
        {
            self.scope_lens_view = v;
        }
        if let Some(v) =
            upload_native_texture_2d(device, queue, &sprites.scope_line_blur, false, has_bc)
        {
            self.scope_line_blur_view = v;
        }
        self.has_scope_sprites = true;
    }

    pub(super) fn make_bind_group(
        &self,
        device: &wgpu::Device,
        scene_view: &wgpu::TextureView,
        flash_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.make_bind_group_with(device, &self.uniform_buf, scene_view, flash_view)
    }

    pub(super) fn make_bind_group_with(
        &self,
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        scene_view: &wgpu::TextureView,
        flash_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pov-overlay-bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.scope_circle_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.scope_lens_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.scope_line_blur_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(scene_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(flash_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.samp_clamp),
                },
            ],
        })
    }
}
