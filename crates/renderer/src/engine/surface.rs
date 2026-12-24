//! Zero-readback native GPU swapchain surface attachment for live desktop viewport presentation.
//!
//! Renders the final post-processed `Rgba8Unorm` output texture directly onto a child `HWND`'s
//! Vulkan/DXGI swapchain via a single fullscreen GPU blit pass, completely bypassing CPU readback,
//! `device.poll(wait_indefinitely)`, Tauri binary IPC copies, and WebGL2 `texSubImage2D`.
#![allow(unsafe_code)]

use crate::gpu::GpuContext;
use std::time::Instant;

const SURFACE_BLIT_WGSL: &str = r"
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var out: VsOut;
    let x = f32((idx & 1u) << 2u) - 1.0;
    let y = f32((idx & 2u) << 1u) - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(src_tex, src_samp, in.uv, 0.0);
}
";

/// Per-viewport attached native swapchain surface and GPU blit pipeline.
pub(super) struct NativeViewportSurface {
    raw_hwnd: isize,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    blit_bgl: wgpu::BindGroupLayout,
    blit_pipeline: wgpu::RenderPipeline,
    blit_sampler: wgpu::Sampler,
    cached_blit_bg: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    needs_reconfigure: bool,
}

impl std::fmt::Debug for NativeViewportSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeViewportSurface")
            .field("raw_hwnd", &self.raw_hwnd)
            .field("size", &(self.config.width, self.config.height))
            .field("format", &self.config.format)
            .field("present_mode", &self.config.present_mode)
            .finish_non_exhaustive()
    }
}

impl NativeViewportSurface {
    #[must_use]
    pub(super) fn raw_hwnd(&self) -> isize {
        self.raw_hwnd
    }

    #[cfg(windows)]
    pub(super) fn attach(
        gpu: &GpuContext,
        raw_hwnd: isize,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        use std::num::NonZeroIsize;

        use raw_window_handle::{
            RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
        };

        let hwnd = NonZeroIsize::new(raw_hwnd)
            .ok_or_else(|| "cannot attach surface to null HWND".to_owned())?;
        let mut win_handle = Win32WindowHandle::new(hwnd);
        win_handle.hinstance =
            crate::win32_surface::current_module_hinstance().and_then(NonZeroIsize::new);
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::Win32(win_handle),
        };
        // SAFETY: `raw_hwnd` is a live Win32 child HWND owned by the desktop shell, and the shell
        // guarantees `detach_surface` completes on this render thread before calling `DestroyWindow`.
        let surface = unsafe { gpu.instance.create_surface_unsafe(target) }
            .map_err(|e| format!("failed to create native wgpu surface: {e}"))?;

        let caps = surface.get_capabilities(&gpu.adapter);
        if caps.formats.is_empty() {
            return Err("native surface reported no supported swapchain formats".to_owned());
        }
        // Prefer linear UNORM formats because `PostProcessStack` outputs display-encoded sRGB.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                *f == wgpu::TextureFormat::Bgra8Unorm || *f == wgpu::TextureFormat::Rgba8Unorm
            })
            .unwrap_or(caps.formats[0]);
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else if caps.present_modes.contains(&wgpu::PresentMode::Immediate) {
            wgpu::PresentMode::Immediate
        } else {
            wgpu::PresentMode::Fifo
        };
        let alpha_mode = caps
            .alpha_modes
            .iter()
            .copied()
            .find(|m| *m == wgpu::CompositeAlphaMode::Opaque)
            .unwrap_or(caps.alpha_modes[0]);

        let mut config = surface
            .get_default_config(&gpu.adapter, width.max(2), height.max(2))
            .ok_or_else(|| "adapter does not support presenting to native surface".to_owned())?;
        config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        config.format = format;
        config.present_mode = present_mode;
        config.desired_maximum_frame_latency = if present_mode == wgpu::PresentMode::Mailbox {
            1
        } else {
            2
        };
        config.alpha_mode = alpha_mode;
        surface.configure(&gpu.device, &config);

        let blit_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("native-surface-blit-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let shader = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("native-surface-blit-shader"),
                source: wgpu::ShaderSource::Wgsl(SURFACE_BLIT_WGSL.into()),
            });
        let layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("native-surface-blit-layout"),
                bind_group_layouts: &[Some(&blit_bgl)],
                immediate_size: 0,
            });
        let blit_pipeline = gpu
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("native-surface-blit-pipe"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: gpu.pipeline_cache.as_ref(),
            });
        let blit_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("native-surface-blit-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        tracing::info!(
            raw_hwnd,
            width = config.width,
            height = config.height,
            ?format,
            ?present_mode,
            "attached zero-readback native GPU swapchain surface"
        );

        Ok(Self {
            raw_hwnd,
            surface,
            config,
            blit_bgl,
            blit_pipeline,
            blit_sampler,
            cached_blit_bg: None,
            needs_reconfigure: false,
        })
    }

    #[cfg(not(windows))]
    pub(super) fn attach(
        _gpu: &GpuContext,
        _raw_hwnd: isize,
        _width: u32,
        _height: u32,
    ) -> Result<Self, String> {
        Err("native child HWND surface is only implemented on Windows".to_owned())
    }

    /// Blits `output_view` onto the swapchain image, submits `encoder`, and presents with ZERO CPU readback.
    pub(super) fn present_output(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
        output_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<Option<[f64; 4]>, String> {
        let start = Instant::now();
        let w = width.max(2);
        let h = height.max(2);
        if self.needs_reconfigure || self.config.width != w || self.config.height != h {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(device, &self.config);
            self.needs_reconfigure = false;
        }

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex) => tex,
            wgpu::CurrentSurfaceTexture::Suboptimal(tex) => {
                // Present this frame cleanly, then reconfigure before the next acquire.
                self.needs_reconfigure = true;
                tex
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(device, &self.config);
                match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(tex)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
                    other => {
                        queue.submit(Some(encoder.finish()));
                        return Err(format!(
                            "swapchain acquire failed after reconfigure: {other:?}"
                        ));
                    }
                }
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                queue.submit(Some(encoder.finish()));
                return Ok(None);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                queue.submit(Some(encoder.finish()));
                return Err("swapchain validation error during acquire".to_owned());
            }
        };

        let acquired = Instant::now();
        let need_bg = !matches!(&self.cached_blit_bg, Some((v, _)) if v == output_view);
        if need_bg {
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("native-surface-blit-bg"),
                layout: &self.blit_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(output_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                    },
                ],
            });
            self.cached_blit_bg = Some((output_view.clone(), bg));
        }
        let blit_bg = &self.cached_blit_bg.as_ref().expect("blit bg cached").1;
        let surf_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("native-surface-blit-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surf_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blit_pipeline);
            pass.set_bind_group(0, blit_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        let recorded = Instant::now();
        let commands = encoder.finish();
        let finished = Instant::now();
        queue.submit(Some(commands));
        let submitted = Instant::now();
        queue.present(frame);
        let presented = Instant::now();
        Ok(Some([
            (acquired - start).as_secs_f64() * 1000.0,
            (finished - recorded).as_secs_f64() * 1000.0,
            (submitted - finished).as_secs_f64() * 1000.0,
            (presented - submitted).as_secs_f64() * 1000.0,
        ]))
    }
}

impl super::NativeSceneEngine {
    /// Attaches (or reuses) a zero-readback native GPU swapchain surface for `viewport_id`.
    pub fn attach_surface_for(
        &mut self,
        viewport_id: &str,
        raw_hwnd: isize,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let _ = self.ensure_viewport(viewport_id);
        let session = self.sessions.get_mut(viewport_id).expect("session exists");
        if session
            .surface
            .as_ref()
            .is_some_and(|s| s.raw_hwnd() == raw_hwnd)
        {
            return Ok(());
        }
        session.surface = None;
        let surf = NativeViewportSurface::attach(&self.gpu, raw_hwnd, width, height)?;
        session.surface = Some(surf);
        Ok(())
    }

    /// Detaches and drops any native GPU swapchain surface bound to `viewport_id`.
    pub fn detach_surface_for(&mut self, viewport_id: &str) {
        if let Some(session) = self.sessions.get_mut(viewport_id) {
            session.surface = None;
        }
    }

    /// Renders a full native Vulkan frame for `viewport_id` and presents directly to its attached
    /// GPU swapchain surface with ZERO CPU readback and ZERO `device.poll` stall.
    pub fn render_frame_to_surface_for(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
    ) -> Result<(), String> {
        if self
            .sessions
            .get(viewport_id)
            .is_none_or(|s| s.surface.is_none())
        {
            return Err(format!(
                "viewport '{viewport_id}' has no attached native surface"
            ));
        }
        let (encoder, output_w, output_h, t_frame_start, t_encode_start, stage_marks) =
            self.encode_frame(viewport_id, css_width, css_height, dt_sec, true);
        self.finish_frame_present(
            encoder,
            viewport_id,
            output_w,
            output_h,
            t_frame_start,
            t_encode_start,
            &stage_marks,
        )
    }

    /// Blits the finished output texture onto the viewport's native swapchain and presents
    /// without waiting for GPU completion or copying any pixels to the CPU.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_frame_present(
        &mut self,
        encoder: wgpu::CommandEncoder,
        viewport_id: &str,
        output_w: u32,
        output_h: u32,
        t_frame_start: std::time::Instant,
        t_encode_start: std::time::Instant,
        stage_marks: &[std::time::Instant; 8],
    ) -> Result<(), String> {
        let session = self.sessions.get_mut(viewport_id).expect("session exists");
        let targets = session.targets.as_ref().expect("targets initialized");
        let surface = session
            .surface
            .as_mut()
            .ok_or_else(|| format!("viewport '{viewport_id}' has no attached native surface"))?;
        let surface_stage_ms = surface.present_output(
            &self.gpu.device,
            &self.gpu.queue,
            encoder,
            &targets.output_view,
            output_w,
            output_h,
        )?;
        let t_presented = std::time::Instant::now();
        let ms = |a: std::time::Instant, b: std::time::Instant| {
            b.duration_since(a).as_secs_f64() * 1000.0
        };
        self.last_frame_timing = super::types::FrameTiming {
            cpu_prep_ms: ms(t_frame_start, t_encode_start),
            cpu_encode_ms: ms(t_encode_start, t_presented),
            surface_stage_ms,
            gpu_wait_ms: 0.0,
            readback_copy_ms: 0.0,
            prep_stage_ms: std::array::from_fn(|i| ms(stage_marks[i], stage_marks[i + 1])),
        };
        Ok(())
    }
}
