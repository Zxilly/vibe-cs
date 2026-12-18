//! FSR 3 temporal super resolution through the official AMD FidelityFX upscaler (Vulkan FFX API).
//! Falls back to FSR 1 (`run_fsr1_pass`) when the FFX DLLs or a Vulkan device are unavailable.

use std::sync::Mutex;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use super::{PostProcessInputs, PostProcessOptions, PostProcessStack};
use crate::upscaler_vk::{
    self, DlssDispatchInputs, DlssUpscaler, FfxDispatchInputs, FfxUpscaler, ffx_abi,
};

const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Fallback frame delta (ms) when replay time is paused (`dt_seconds <= 0`).
const DEFAULT_FRAME_TIME_MS: f32 = 1000.0 / 64.0;

/// Per-frame temporal description produced by the engine jitter stage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fsr3Frame {
    /// Sub-pixel jitter in render pixels (+x right, +y down).
    pub jitter_px: [f32; 2],
    pub unjittered_view_proj: Mat4,
    pub prev_unjittered_view_proj: Mat4,
    /// Unjittered projection (near / far / depth direction are derived from it).
    pub proj: Mat4,
    pub fov_y_rad: f32,
    pub eye: Vec3,
    /// Discard history and re-initialize from the current upscaled frame.
    pub reset_history: bool,
    pub frame_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Fsr3Uniforms {
    inv_vp: [[f32; 4]; 4],
    prev_vp: [[f32; 4]; 4],
    eye: [f32; 4],
    sizes: [f32; 4],
    jitter: [f32; 4],
    aperture: [f32; 4],
}

/// Active temporal upscaler backend selected by [`PostProcessStack::prepare_fsr3`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveBackend {
    None,
    Fsr3,
    Dlss,
}

/// Lazily-created temporal upscaler GPU resources (AMD FSR 3.1 + NVIDIA DLSS 4, owned by [`PostProcessStack`]).
pub(super) struct Fsr3State {
    buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    dummy_reactive: wgpu::TextureView,
    inputs_bgl: wgpu::BindGroupLayout,
    inputs_pipe: wgpu::RenderPipeline,
    output: Option<(wgpu::Texture, wgpu::TextureView)>,
    size: (u32, u32),
    ffx: Mutex<Option<FfxUpscaler>>,
    ffx_error: Option<String>,
    dlss: Mutex<Option<DlssUpscaler>>,
    dlss_error: Option<String>,
    active: ActiveBackend,
    reset: bool,
}

fn output_tex(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    w: u32,
    h: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("temporal-upscaler-output"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OUTPUT_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    // Clear once via wgpu so wgpu's TextureInitTracker marks the texture initialized and never
    // lazily zeroes out the first external Vulkan FFX/DLSS dispatch result.
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("temporal-upscaler-output-init"),
    });
    drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("temporal-upscaler-output-clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    }));
    queue.submit([enc.finish()]);
    (tex, view)
}

impl Fsr3State {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fsr3-inputs-ubo"),
            size: size_of::<Fsr3Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fsr3-linear-clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let dummy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fsr3-reactive-dummy"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            dummy.as_image_copy(),
            &[0u8, 0, 0, 0],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let dummy_reactive = dummy.create_view(&wgpu::TextureViewDescriptor::default());
        let (inputs_bgl, inputs_pipe) = super::fsr3_inputs::build_pipeline(device);
        Self {
            buf,
            sampler,
            dummy_reactive,
            inputs_bgl,
            inputs_pipe,
            output: None,
            size: (0, 0),
            ffx: Mutex::new(None),
            ffx_error: None,
            dlss: Mutex::new(None),
            dlss_error: None,
            active: ActiveBackend::None,
            reset: true,
        }
    }
}

impl PostProcessStack {
    /// Installs the engine's temporal frame description used by the next `execute*` call.
    pub fn set_fsr3_frame(&mut self, frame: Option<Fsr3Frame>) {
        self.fsr3_frame = frame;
    }

    /// Discards temporal history on the next FSR 3 frame (seek / cut / explicit invalidate).
    pub fn request_fsr3_reset(&mut self) {
        self.fsr3_force_reset = true;
    }

    /// Prepares the official temporal upscaler context (NVIDIA DLSS 4 or AMD FSR 3.1) + inputs.
    /// Returns `false` (=> FSR 1 fallback) if inactive or unavailable on this device.
    pub(super) fn prepare_fsr3(
        &mut self,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
    ) -> bool {
        if !inputs.quality.temporal_upscaler_active() || inputs.depth_multisampled {
            self.fsr3_force_reset = true;
            return false;
        }
        let Some(frame) = self.fsr3_frame else {
            return false;
        };
        let device = self.device.clone();
        let state = self
            .fsr3
            .get_or_insert_with(|| Fsr3State::new(&device, queue));
        let (out_w, out_h) = (inputs.output_width.max(1), inputs.output_height.max(1));
        let render = (inputs.render_width.max(1), inputs.render_height.max(1));
        let mut realloc = false;
        if state.size != (out_w, out_h) || state.output.is_none() {
            state.output = Some(output_tex(&device, queue, out_w, out_h));
            state.size = (out_w, out_h);
            realloc = true;
        }
        let depth_range = upscaler_vk::depth_range_from_projection(&frame.proj);
        let inverted = depth_range.inverted;
        let prev_active = state.active;
        state.active = ActiveBackend::None;

        if inputs.quality.dlss_active() && state.dlss_error.is_none() {
            let dlss = state
                .dlss
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mode = inputs.quality.fsr_mode;
            if dlss
                .as_ref()
                .is_none_or(|d| d.render != render || d.display != (out_w, out_h) || d.mode != mode)
            {
                *dlss = None;
                match DlssUpscaler::new(&device, queue, render, (out_w, out_h), mode, inverted) {
                    Ok(d) => {
                        *dlss = Some(d);
                        state.active = ActiveBackend::Dlss;
                        realloc = true;
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "official NVIDIA DLSS 4 unavailable; falling back to FSR 3.1");
                        if std::env::var_os("VIBE_CS_NGX_LOG").is_some() {
                            #[allow(clippy::print_stderr)]
                            {
                                eprintln!(
                                    "[DLSS4 ERROR] render={render:?} out=({out_w},{out_h}) mode={mode:?}: {e}"
                                );
                            }
                        }
                        state.dlss_error = Some(e);
                    }
                }
            } else {
                state.active = ActiveBackend::Dlss;
            }
        }

        if state.active == ActiveBackend::None {
            if !upscaler_vk::fsr3_available() || state.ffx_error.is_some() {
                return false;
            }
            let mut flags = ffx_abi::FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE
                | ffx_abi::FFX_UPSCALE_ENABLE_AUTO_EXPOSURE;
            if inverted {
                flags |= ffx_abi::FFX_UPSCALE_ENABLE_DEPTH_INVERTED;
            }
            let ffx = state
                .ffx
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if ffx.as_ref().is_none_or(|f| {
                f.max_render != render || f.display != (out_w, out_h) || f.flags != flags
            }) {
                *ffx = None;
                match FfxUpscaler::new(&device, render, (out_w, out_h), flags) {
                    Ok(f) => *ffx = Some(f),
                    Err(e) => {
                        tracing::warn!(error = %e, "official AMD FSR unavailable; using FSR 1");
                        state.ffx_error = Some(e);
                        return false;
                    }
                }
                realloc = true;
            }
            state.active = ActiveBackend::Fsr3;
        }

        if prev_active != state.active {
            realloc = true;
        }
        if let Some(t) = self
            .targets
            .as_mut()
            .filter(|t| t.fsr3_motion.is_none() || t.fsr3_reactive.is_none())
        {
            let (motion, reactive) =
                super::fsr3_inputs::create_targets(&device, t.render_w, t.render_h);
            t.fsr3_motion = Some(motion);
            t.fsr3_reactive = Some(reactive);
        }
        let reset = frame.reset_history || realloc || self.fsr3_force_reset;
        self.fsr3_force_reset = false;
        state.reset = reset;
        let u = Fsr3Uniforms {
            inv_vp: frame.unjittered_view_proj.inverse().to_cols_array_2d(),
            prev_vp: frame.prev_unjittered_view_proj.to_cols_array_2d(),
            eye: [frame.eye.x, frame.eye.y, frame.eye.z, 1.0],
            sizes: [render.0 as f32, render.1 as f32, out_w as f32, out_h as f32],
            jitter: [
                frame.jitter_px[0],
                frame.jitter_px[1],
                if reset { 1.0 } else { 0.0 },
                1.0,
            ],
            aperture: inputs.aperture,
        };
        queue.write_buffer(&state.buf, 0, bytemuck::bytes_of(&u));
        true
    }

    /// Builds motion / reactive inputs, invokes `draw_dynamic_motion` to stamp per-object actor &
    /// viewmodel motion vectors, and runs the active temporal upscaler (NVIDIA DLSS 4 or AMD FSR 3.1).
    pub(super) fn run_fsr3_pass<F>(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        options: &PostProcessOptions<'_>,
        draw_dynamic_motion: F,
    ) -> wgpu::TextureView
    where
        F: FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView),
    {
        let state = self.fsr3.as_ref().expect("fsr3 prepared");
        let targets = self.targets.as_mut().expect("targets initialized");
        let frame = self.fsr3_frame.expect("fsr3 frame installed");
        let (Some(motion), Some(reactive), Some((out_tex, out_view))) =
            (&targets.fsr3_motion, &targets.fsr3_reactive, &state.output)
        else {
            unreachable!("fsr3 inputs prepared")
        };
        let fire_reactive = options
            .reactive_fire_view
            .or(options.fire_bloom_view)
            .unwrap_or(&state.dummy_reactive);
        let smoke_reactive = options.reactive_smoke_view.unwrap_or(&state.dummy_reactive);
        let vm_depth = options
            .vm_depth_view
            .unwrap_or(&self.fallback_vm_depth_one.view);
        let frame_time_ms = if inputs.dt_seconds.is_finite() && inputs.dt_seconds > 1e-4 {
            (inputs.dt_seconds * 1000.0).clamp(1.0, 100.0)
        } else {
            DEFAULT_FRAME_TIME_MS
        };
        super::fsr3_inputs::run_inputs_pass(
            encoder,
            &self.device,
            &state.inputs_bgl,
            &state.inputs_pipe,
            &super::fsr3_inputs::InputsPassViews {
                uniforms: &state.buf,
                depth: inputs.depth_view,
                reactive_src: fire_reactive,
                smoke_src: smoke_reactive,
                vm_depth,
                sampler: &state.sampler,
                motion_out: &motion.view,
                reactive_out: &reactive.view,
            },
            &mut targets.fsr3_inputs_bg_cache,
        );
        draw_dynamic_motion(encoder, &motion.view);
        if state.active == ActiveBackend::Dlss {
            let dlss_in = DlssDispatchInputs {
                color_view: inputs.hdr_view,
                depth_view: inputs.depth_view,
                motion_view: &motion.view,
                reactive_view: &reactive.view,
                output_view: out_view,
                jitter_px: frame.jitter_px,
                motion_vector_scale: [inputs.render_width as f32, inputs.render_height as f32],
                render_size: (inputs.render_width, inputs.render_height),
                frame_time_ms,
                reset: state.reset,
            };
            let mut dlss = state
                .dlss
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let res = dlss
                .as_mut()
                .map_or(Err("dlss context missing".into()), |d| {
                    d.dispatch(queue, encoder, &dlss_in)
                });
            drop(dlss);
            let dlss_out = out_view.clone();
            match res {
                Ok(()) => {
                    return self.run_rcas_only(
                        encoder,
                        queue,
                        &dlss_out,
                        inputs.quality.fsr_sharpness,
                    );
                }
                Err(e) => {
                    tracing::error!(error = %e, "official NVIDIA DLSS 4 dispatch failed; FSR 1 this frame");
                    return self.run_fsr1_pass(encoder, queue, inputs);
                }
            }
        }
        let depth_range = upscaler_vk::depth_range_from_projection(&frame.proj);
        let near = depth_range.near;
        let far = depth_range.far;
        let dispatch = FfxDispatchInputs {
            color: inputs.hdr_view.texture(),
            depth: inputs.depth_view.texture(),
            motion: &motion.tex,
            reactive: &reactive.tex,
            output: out_tex,
            jitter_px: frame.jitter_px,
            motion_vector_scale: [inputs.render_width as f32, inputs.render_height as f32],
            render_size: (inputs.render_width, inputs.render_height),
            sharpness: inputs.quality.fsr_sharpness.clamp(0.0, 1.0),
            frame_time_ms,
            reset: state.reset,
            camera_near: near,
            camera_far: far,
            fov_y_rad: frame.fov_y_rad,
        };
        let mut ffx = state
            .ffx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = ffx.as_mut().map_or(Err("ffx context missing".into()), |f| {
            f.dispatch(queue, encoder, &dispatch)
        });
        let ffx_out = out_view.clone();
        drop(ffx);
        match result {
            Ok(()) => ffx_out,
            Err(e) => {
                tracing::error!(error = %e, "official AMD FSR dispatch failed; FSR 1 this frame");
                self.run_fsr1_pass(encoder, queue, inputs)
            }
        }
    }

    /// Provider version string of the live official FSR context (if any).
    #[must_use]
    pub fn fsr3_provider_version(&self) -> Option<String> {
        let state = self.fsr3.as_ref()?;
        let ffx = state
            .ffx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ffx.as_ref().map(|f| f.provider_version.clone())
    }
}

#[cfg(test)]
impl PostProcessStack {
    /// Display-res HDR output texture written by the most recent official FSR frame.
    pub(super) fn fsr3_history_texture(&self) -> Option<&wgpu::Texture> {
        self.fsr3
            .as_ref()
            .and_then(|s| s.output.as_ref().map(|(t, _)| t))
    }
}
