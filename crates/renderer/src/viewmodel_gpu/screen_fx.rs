//! First-person screen states drawn by the POV overlay pass: low-HP desaturation with a red
//! edge pulse, underwater grade + wave warp, inside-smoke grade, and the official CS2
//! `#48` `csgo_flashbang_overlay:6a69fccf` (`client.dll` RVA `0x11e3937`) pass.
//! Fully skipped (no copy, no draw) when none of them is active.

use bytemuck::{Pod, Zeroable};

use super::helpers::create_copy_texture;
use super::pov_overlay::SceneCopyTarget;
use super::{PovOverlayRenderer, PovOverlayUniforms};

/// HP below which the low-health grade kicks in (dead players get no grade).
pub const POV_LOW_HEALTH_THRESHOLD: i32 = 35;

/// Camera / player state feeding the first-person screen FX.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PovScreenState {
    pub health: i32,
    /// Eye below an active water surface.
    pub underwater: bool,
    /// Smoke density `[0, 1]` sampled from the occupied voxels at the eye.
    pub smoke_density: f32,
    /// Seconds driving the HP pulse and water warp.
    pub time_sec: f32,
}

/// `[[low_hp, 0, underwater, smoke], [0, time, 0, 0]]`, or `None` when inactive.
#[must_use]
pub fn pov_screen_fx_params(s: &PovScreenState) -> Option<[[f32; 4]; 2]> {
    let low_hp = if s.health > 0 && s.health < POV_LOW_HEALTH_THRESHOLD {
        0.4 + 0.6 * (1.0 - s.health as f32 / POV_LOW_HEALTH_THRESHOLD as f32)
    } else {
        0.0
    };
    let underwater = f32::from(u8::from(s.underwater));
    let smoke = s.smoke_density.clamp(0.0, 1.0);
    if low_hp <= 0.0 && underwater <= 0.0 && smoke <= 0.0 {
        return None;
    }
    Some([
        [low_hp, 0.0, underwater, smoke],
        [0.0, s.time_sec, 0.0, 0.0],
    ])
}

impl PovOverlayRenderer {
    /// Copies the presented frame and redraws it through `fs_screen_fx`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_screen_fx(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_tex: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        size: (u32, u32),
        target_format: wgpu::TextureFormat,
        params: [[f32; 4]; 2],
    ) {
        let (width, height) = size;
        let scene_copy = self.ensure_scene_copy(device, width, height, target_format);
        encoder.copy_texture_to_texture(
            target_tex.as_image_copy(),
            scene_copy.texture.as_image_copy(),
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let u = PovOverlayUniforms {
            screen_fx: params[0],
            screen_fx_extra: params[1],
            ..bytemuck::Zeroable::zeroed()
        };
        queue.write_buffer(&self.screen_fx_buf, 0, bytemuck::bytes_of(&u));
        let scene_view = self.scene_copy.as_ref().expect("scene copy").view.clone();
        let bg = self.make_bind_group_with(
            device,
            &self.screen_fx_buf,
            &scene_view,
            &self.fallback_transparent,
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pov-screen-fx-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.screen_fx_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Scene-copy texture shared by the screen FX and flashbang passes (reallocated on resize).
    pub(super) fn ensure_scene_copy(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> &SceneCopyTarget {
        let needs_realloc = self
            .scene_copy
            .as_ref()
            .is_none_or(|c| c.width != width || c.height != height || c.format != format);
        if needs_realloc {
            let (texture, view) =
                create_copy_texture(device, "pov-scene-copy", width, height, format);
            self.scene_copy = Some(SceneCopyTarget {
                texture,
                view,
                width,
                height,
                format,
            });
        }
        self.scene_copy.as_ref().expect("scene copy")
    }
}

/// Uniform parameters for CS2 `#48` `csgo_flashbang_overlay:6a69fccf` (`client.dll` RVA `0x11e3937`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
#[allow(dead_code)]
pub(crate) struct CsgoFlashbangParams {
    /// `[g_flFlashbangAlpha, g_flFlashbangScreenshotAlpha, inv_width, inv_height]`.
    pub(crate) params: [f32; 4],
}

#[allow(dead_code)]
impl CsgoFlashbangParams {
    #[must_use]
    pub(crate) fn new(flash_alpha: f32, screenshot_alpha: f32, width: u32, height: u32) -> Self {
        Self {
            params: [
                flash_alpha.clamp(0.0, 1.0),
                screenshot_alpha.clamp(0.0, 1.0),
                1.0 / width.max(1) as f32,
                1.0 / height.max(1) as f32,
            ],
        }
    }
}

/// Official CS2 `#48` `csgo_flashbang_overlay` (`6a69fccf`) GPU pass supporting both direct
/// linear-target additive blending (`ONE + ONE`) and display-space `Rgba8Unorm` compositing.
#[allow(dead_code)]
pub(crate) struct CsgoFlashbangOverlayPass {
    bgl: wgpu::BindGroupLayout,
    additive_pipeline: wgpu::RenderPipeline,
    srgb_composite_pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    point_clamp: wgpu::Sampler,
}

impl std::fmt::Debug for CsgoFlashbangOverlayPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CsgoFlashbangOverlayPass")
            .finish_non_exhaustive()
    }
}

#[allow(dead_code)]
impl CsgoFlashbangOverlayPass {
    /// Creates both the official linear-additive (`fs_flashbang_additive`) and display-space
    /// composite (`fs_flashbang_srgb_composite`) pipelines for `target_format`.
    #[must_use]
    pub(crate) fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("csgo-flashbang-overlay-shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/csgo_flashbang_overlay.wgsl").into(),
            ),
        });
        let tex2d = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("csgo-flashbang-overlay-bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                tex2d(3),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("csgo-flashbang-overlay-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let make_pipe = |label, entry, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let additive_blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        });
        let additive_pipeline = make_pipe(
            "csgo-flashbang-additive-pipe",
            "fs_flashbang_additive",
            additive_blend,
        );
        let srgb_composite_pipeline = make_pipe(
            "csgo-flashbang-srgb-pipe",
            "fs_flashbang_srgb_composite",
            None,
        );
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("csgo-flashbang-overlay-ubo"),
            size: std::mem::size_of::<CsgoFlashbangParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let point_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("csgo-flashbang-point-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        Self {
            bgl,
            additive_pipeline,
            srgb_composite_pipeline,
            uniform_buf,
            point_clamp,
        }
    }

    /// Encodes the verbatim CS2 linear-additive flashbang overlay (`ONE + ONE`, zero scene copy).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_additive(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &CsgoFlashbangParams,
        flashbang_frame_view: &wgpu::TextureView,
        target_view: &wgpu::TextureView,
    ) {
        self.encode_inner(
            device,
            queue,
            encoder,
            params,
            flashbang_frame_view,
            flashbang_frame_view,
            target_view,
            &self.additive_pipeline,
            "csgo-flashbang-additive",
        );
    }

    /// Encodes the flashbang overlay onto a non-sRGB-view `Rgba8Unorm` display target.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_srgb_composite(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &CsgoFlashbangParams,
        flashbang_frame_view: &wgpu::TextureView,
        scene_copy_view: &wgpu::TextureView,
        target_view: &wgpu::TextureView,
    ) {
        self.encode_inner(
            device,
            queue,
            encoder,
            params,
            flashbang_frame_view,
            scene_copy_view,
            target_view,
            &self.srgb_composite_pipeline,
            "csgo-flashbang-srgb-composite",
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_inner(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &CsgoFlashbangParams,
        flashbang_frame_view: &wgpu::TextureView,
        scene_view: &wgpu::TextureView,
        target_view: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        label: &str,
    ) {
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(params));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(flashbang_frame_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.point_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(scene_view),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::GpuContext;

    #[test]
    fn screen_fx_is_a_no_op_when_no_state_is_active() {
        assert_eq!(pov_screen_fx_params(&PovScreenState::default()), None);
        let healthy = PovScreenState {
            health: 100,
            time_sec: 3.0,
            ..PovScreenState::default()
        };
        assert_eq!(pov_screen_fx_params(&healthy), None);
        let replay_health = PovScreenState {
            health: 46,
            ..PovScreenState::default()
        };
        assert_eq!(pov_screen_fx_params(&replay_health), None);
    }

    #[test]
    fn screen_fx_activates_each_cs2_state() {
        let low = pov_screen_fx_params(&PovScreenState {
            health: 20,
            ..PovScreenState::default()
        })
        .unwrap();
        assert!(low[0][0] > 0.4);
        let water = pov_screen_fx_params(&PovScreenState {
            health: 90,
            underwater: true,
            ..PovScreenState::default()
        });
        assert_eq!(water.unwrap()[0][2], 1.0);
        let smoke = pov_screen_fx_params(&PovScreenState {
            health: 90,
            smoke_density: 0.6,
            ..PovScreenState::default()
        });
        assert_eq!(smoke.unwrap()[0][3], 0.6);
    }

    #[test]
    fn csgo_flashbang_overlay_executes_both_paths_on_gpu() {
        let Ok(gpu) = GpuContext::new(None) else {
            return;
        };
        let fmt = wgpu::TextureFormat::Rgba8Unorm;
        let pass = CsgoFlashbangOverlayPass::new(&gpu.device, fmt);
        let make = |label: &str, usage| {
            let t = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: fmt,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let v = t.create_view(&wgpu::TextureViewDescriptor::default());
            (t, v)
        };
        let (_f_t, f_v) = make("fb-frame", wgpu::TextureUsages::TEXTURE_BINDING);
        let (_s_t, s_v) = make("fb-scene", wgpu::TextureUsages::TEXTURE_BINDING);
        let (_o_t, o_v) = make("fb-out", wgpu::TextureUsages::RENDER_ATTACHMENT);
        let params = CsgoFlashbangParams::new(0.75, 0.5, 8, 8);

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        pass.encode_additive(&gpu.device, &gpu.queue, &mut enc, &params, &f_v, &o_v);
        pass.encode_srgb_composite(&gpu.device, &gpu.queue, &mut enc, &params, &f_v, &s_v, &o_v);
        gpu.queue.submit([enc.finish()]);
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }
}
