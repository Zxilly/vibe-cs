//! Multi-pass native CS2 post-processing stack (wgpu / Vulkan + DX12).
//!
//! Executes the full Source 2 post-processing pipeline in a single CommandEncoder:
//! 1. **SAO** (sao.wgsl): Half-resolution 11-tap Scalable Ambient Obscurance + 2-pass bilateral
//!    depth-aware blur (Rg32Float).
//! 2. **Auto-Exposure** (exposure.wgsl): 256-bin log-luminance compute histogram, 50th-percentile
//!    metering with bounded shadow/highlight tails and exponential EV adaptation (R32Float ping-pong).
//! 3. **SourceBloom** (loom.wgsl): 4-mip pyramid with Jimenez 13-tap 1/4-res downsample +
//!    threshold, separable symmetric 5-tap Gaussian blur per mip, and 9-tap tent / 4-corner upsample.
//! 4. **Spatial FSR 1** (sr1.wgsl): Edge-Adaptive Spatial Upsampling (EASU, 12-tap Lanczos2) +
//!    Robust Contrast-Adaptive Sharpening (RCAS) in reversible compressed HDR space.
//! 5. **Composite** (post.wgsl s_composite): Full-res bilateral SAO upsample, auto-exposure,
//!    add/screen/blur bloom composition, CS2 VPOST filmic tonemapping, 3D LUT tetrahedral color
//!    correction, view fade, and camera aperture letterboxing.
//! 6. **CMAA2** (cmaa2.wgsl): post-tonemap edge-aware AA on the 1x non-temporal path.

mod actor_motion;
mod bloom;
mod cmaa2;
mod composite;
mod exposure;
mod fsr1;
mod fsr3;
mod fsr3_inputs;
#[cfg(test)]
mod tests_actor_motion;
#[cfg(test)]
mod tests_exposure;
#[cfg(test)]
mod tests_fsr3;
#[cfg(test)]
mod tests_upscaler_signs;
pub use actor_motion::{ActorMotionPass, DynamicMotionPass};
pub use fsr3::Fsr3Frame;
mod lut;
mod pass_helpers;
mod pipelines;
mod sao;
mod targets;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_gamma_bloom;
#[cfg(test)]
mod tests_vpost_effects;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use vibe_cs_source_assets::{NativeBloom, NativeExposure, NativePostEffects, NativeTonemap};

use crate::{
    engine::RenderQuality,
    gpu::GpuContext,
};

use lut::LutGpu;
use targets::{PostTargets, TexturePair};

pub(super) const BLOOM_MIP_COUNT: usize = 4;
pub(super) const BLOOM_BASE_DIVISOR: u32 = 4;
pub(super) const BLOOM_MIN_EXTENT: u32 = 16;
pub(super) const ENGINE_EXPOSURE_FACTOR: f32 = 2.8;
/// Default display gamma matching 968dc392:scenePostProcess.ts::POST_PROCESS_CONFIG.defaultFullScreenGamma.
pub const DEFAULT_FULL_SCREEN_GAMMA: f32 = 2.2;
pub(super) const REFERENCE_GAMMA: f32 = 2.2;
pub(super) const SAO_RADIUS: f32 = 24.0;
pub(super) const SAO_BIAS: f32 = 0.55;
pub(super) const SAO_SKY_DEPTH: f32 = 0.9999;
pub(super) const SAO_DEPTH_KEY_SCALE: f32 = 2000.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct SaoUniforms {
    pub(super) depth_proj: [f32; 4],
    pub(super) view_ray: [f32; 4],
    pub(super) size_params: [f32; 4],
    pub(super) blur_params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct BloomUniforms {
    pub(super) thresh_params: [f32; 4],
    pub(super) exposure_params: [f32; 4],
    pub(super) pass_params: [f32; 4],
    pub(super) src_tint: [f32; 4],
    pub(super) cur_tint: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct ExposureUniforms {
    pub(super) metering_bounds: [f32; 4],
    pub(super) metering_flags: [f32; 4],
    pub(super) adapt_params: [f32; 4],
    pub(super) frame_params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct Fsr1Uniforms {
    pub(super) params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct CompositeUniforms {
    pub(super) bloom_uv: [f32; 4],
    pub(super) bloom_weights: [f32; 4],
    pub(super) exposure_info: [f32; 4],
    pub(super) lut_info: [f32; 4],
    pub(super) ao_info: [f32; 4],
    pub(super) misc: [f32; 4],
    pub(super) fade_color: [f32; 4],
    /// `[vignette_start, vignette_end, vignette_strength, grain_strength]`
    pub(super) vignette: [f32; 4],
    /// `[local_contrast, chromatic_aberration, grain_time, 0]`
    pub(super) effects: [f32; 4],
}

/// Per-frame inputs consumed by [`PostProcessStack::execute`].
pub struct PostProcessInputs<'a> {
    /// Resolved single-sample linear HDR scene color (`Rgba16Float`, `render_width 鑴?render_height`).
    pub hdr_view: &'a wgpu::TextureView,
    /// Scene depth texture (`Depth32Float`, `render_width 鑴?render_height`, 1x or MSAA).
    pub depth_view: &'a wgpu::TextureView,
    /// True if `depth_view` is multisampled (`sample_count > 1`).
    pub depth_multisampled: bool,
    pub render_width: u32,
    pub render_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub z_near: f32,
    pub z_far: f32,
    /// Perspective projection matrix used to reconstruct view-space positions for SAO.
    pub proj_matrix: Mat4,
    pub tonemap: NativeTonemap,
    pub exposure: NativeExposure,
    pub bloom: Option<NativeBloom>,
    pub quality: RenderQuality,
    /// Normalized `[x0, y0, x1, y1]` active viewport aperture for letterboxing.
    pub aperture: [f32; 4],
    pub letterbox_enabled: bool,
    /// Elapsed seconds since previous frame (used for EV temporal adaptation).
    pub dt_seconds: f32,
    /// Set true on camera cut / map switch to snap auto-exposure immediately.
    pub reset_history: bool,
    /// Optional view-fade overlay color `[r, g, b, alpha]`.
    pub fade_color: [f32; 4],
    /// `0.0` = alpha blend toward `fade_color`, `1.0` = modulate scene by `fade_color`.
    pub fade_mode: f32,
    /// Blend weight toward default (ungraded) color: `0.0` = full 3D LUT, `1.0` = bypass LUT.
    pub color_correction_default_weight: f32,
    /// Camera-blended VPOST vignette, local contrast, grain and chromatic aberration.
    pub effects: NativePostEffects,
}

/// Optional per-frame view overrides & isolated effects bloom input for [`PostProcessStack::execute_with_options`].
///
/// Kept alongside [`PostProcessInputs`] so existing callers remain source-compatible while Wave 5
/// wires `full_screen_gamma` (P2-1) and smoke-occluded `fire_bloom_view` (P1-13).
#[derive(Clone, Copy)]
pub struct PostProcessOptions<'a> {
    /// Display gamma applied at composite (`pow(display, full_screen_gamma / 2.2)`). Defaults to `2.2`.
    pub full_screen_gamma: f32,
    /// Optional isolated HDR 1x texture containing smoke-occluded fire/HE bloom radiance
    /// composited into bloom mip 0 before Gaussian blur & tent upsample (`968dc392:sourceBloom.ts`).
    pub fire_bloom_view: Option<&'a wgpu::TextureView>,
    /// Optional isolated fire/HE radiance view for temporal upscaler reactive masking even when
    /// bloom is disabled (falls back to `fire_bloom_view`).
    pub reactive_fire_view: Option<&'a wgpu::TextureView>,
    /// Optional half-res premultiplied volumetric smoke color+alpha view for temporal reactivity.
    pub reactive_smoke_view: Option<&'a wgpu::TextureView>,
    /// Optional full-res depth-resolved smoke opacity mask (`R8Unorm`) for SAO bleed suppression.
    pub smoke_mask_view: Option<&'a wgpu::TextureView>,
    /// Optional 1x POV viewmodel depth texture (`Depth32Float`) so world SAO and temporal
    /// background reprojection never bleed onto the first-person weapon & hands.
    pub vm_depth_view: Option<&'a wgpu::TextureView>,
}

impl Default for PostProcessOptions<'_> {
    fn default() -> Self {
        Self {
            full_screen_gamma: DEFAULT_FULL_SCREEN_GAMMA,
            fire_bloom_view: None,
            reactive_fire_view: None,
            reactive_smoke_view: None,
            smoke_mask_view: None,
            vm_depth_view: None,
        }
    }
}

impl std::fmt::Debug for PostProcessOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostProcessOptions")
            .field("full_screen_gamma", &self.full_screen_gamma)
            .field("has_fire_bloom_view", &self.fire_bloom_view.is_some())
            .finish()
    }
}

impl std::fmt::Debug for PostProcessInputs<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostProcessInputs")
            .field("render_size", &(self.render_width, self.render_height))
            .field("output_size", &(self.output_width, self.output_height))
            .field("depth_multisampled", &self.depth_multisampled)
            .field("quality", &self.quality)
            .finish_non_exhaustive()
    }
}

/// Complete multi-pass CS2 post-processing stack (SAO + Bloom + Auto-Exposure + FSR 1 + 3D LUT + Filmic Tonemap).
pub struct PostProcessStack {
    device: Arc<wgpu::Device>,
    output_format: wgpu::TextureFormat,

    // Samplers
    linear_clamp: wgpu::Sampler,

    // Fallbacks & persistent 1x1 exposure ping-pong
    fallback_black_hdr: TexturePair,
    fallback_sao_white: TexturePair,
    fallback_smoke_zero: TexturePair,
    fallback_vm_depth_one: TexturePair,
    expo_history: [TexturePair; 2],
    expo_history_index: usize,
    expo_initialized: bool,
    lut: LutGpu,

    // Bind group layouts
    sao_est_single_bgl: wgpu::BindGroupLayout,
    sao_est_msaa_bgl: wgpu::BindGroupLayout,
    sao_blur_bgl: wgpu::BindGroupLayout,
    bloom_single_bgl: wgpu::BindGroupLayout,
    bloom_msaa_bgl: wgpu::BindGroupLayout,
    bloom_filter_bgl: wgpu::BindGroupLayout,
    fire_bloom_bgl: wgpu::BindGroupLayout,
    expo_hist_bgl: wgpu::BindGroupLayout,
    expo_adapt_bgl: wgpu::BindGroupLayout,
    fsr1_bgl: wgpu::BindGroupLayout,
    comp_g0_single_bgl: wgpu::BindGroupLayout,
    comp_g0_msaa_bgl: wgpu::BindGroupLayout,
    comp_g1_bgl: wgpu::BindGroupLayout,

    // Pipelines
    sao_est_single_pipe: wgpu::RenderPipeline,
    sao_est_msaa_pipe: wgpu::RenderPipeline,
    sao_blur_pipe: wgpu::RenderPipeline,
    bloom_thresh_single_pipe: wgpu::RenderPipeline,
    bloom_thresh_msaa_pipe: wgpu::RenderPipeline,
    bloom_down_pipe: wgpu::RenderPipeline,
    bloom_blur_pipe: wgpu::RenderPipeline,
    bloom_tent_pipe: wgpu::RenderPipeline,
    bloom_final_pipe: wgpu::RenderPipeline,
    fire_bloom_add_pipe: wgpu::RenderPipeline,
    expo_hist_pipe: wgpu::ComputePipeline,
    expo_adapt_pipe: wgpu::RenderPipeline,
    fsr1_easu_pipe: wgpu::RenderPipeline,
    fsr1_rcas_pipe: wgpu::RenderPipeline,
    comp_single_pipe: wgpu::RenderPipeline,
    comp_msaa_pipe: wgpu::RenderPipeline,

    // Persistent view setting (`968dc392:scenePostProcess.ts::setView`)
    full_screen_gamma: f32,

    // Per-pass uniform buffers (isolated so single CommandEncoder has zero write_buffer races)
    sao_est_buf: wgpu::Buffer,
    sao_blur_h_buf: wgpu::Buffer,
    sao_blur_v_buf: wgpu::Buffer,
    bloom_thresh_buf: wgpu::Buffer,
    bloom_down_bufs: [wgpu::Buffer; BLOOM_MIP_COUNT - 1],
    bloom_blur_h_bufs: [wgpu::Buffer; BLOOM_MIP_COUNT],
    bloom_blur_v_bufs: [wgpu::Buffer; BLOOM_MIP_COUNT],
    bloom_up_bufs: [wgpu::Buffer; BLOOM_MIP_COUNT - 1],
    expo_buf: wgpu::Buffer,
    /// 256 x `u32` log-luminance histogram bins (cleared and rebuilt every metered frame).
    expo_hist_buf: wgpu::Buffer,
    fsr1_buf: wgpu::Buffer,
    fsr3: Option<fsr3::Fsr3State>,
    fsr3_frame: Option<Fsr3Frame>,
    fsr3_force_reset: bool,
    cmaa2: cmaa2::Cmaa2Pass,
    post_g0_buf: wgpu::Buffer,
    comp_g1_buf: wgpu::Buffer,
    /// Seconds of animated film grain, wrapped to keep the hash precise.
    grain_time: f32,

    // Resolution-dependent offscreen targets
    targets: Option<PostTargets>,
}

impl std::fmt::Debug for PostProcessStack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostProcessStack")
            .field("output_format", &self.output_format)
            .field("has_lut", &self.lut.has_lut)
            .field("lut_size", &self.lut.size)
            .field("expo_initialized", &self.expo_initialized)
            .finish_non_exhaustive()
    }
}

impl PostProcessStack {
    /// Creates a new [`PostProcessStack`] targeting `Rgba8Unorm` (the engine's offscreen packet format).
    pub fn new(gpu: &GpuContext) -> Self {
        Self::new_with_format(gpu, wgpu::TextureFormat::Rgba8Unorm)
    }

    /// Resets auto-exposure temporal history so the next frame snaps immediately to metered EV.
    pub fn invalidate_exposure_history(&mut self) {
        self.expo_initialized = false;
        self.fsr3_force_reset = true;
    }

    /// Sets the display gamma applied at final composite (`pow(display, gamma / 2.2)`).
    /// Matches `968dc392:scenePostProcess.ts::setView({ fullScreenGamma })`.
    pub fn set_full_screen_gamma(&mut self, gamma: f32) {
        self.full_screen_gamma = if gamma.is_finite() && gamma > 0.05 {
            gamma
        } else {
            DEFAULT_FULL_SCREEN_GAMMA
        };
    }

    /// Returns the configured display gamma (defaults to `2.2`).
    pub const fn full_screen_gamma(&self) -> f32 {
        self.full_screen_gamma
    }

    /// Returns the quarter-resolution target dimensions `(w, h)` matching CS2's isolated
    /// fire/HE bloom render target (`968dc392:scenePostProcess.ts::bloomQuarterRes`).
    pub fn fire_bloom_target_size(render_width: u32, render_height: u32) -> (u32, u32) {
        (
            (render_width / BLOOM_BASE_DIVISOR).max(1),
            (render_height / BLOOM_BASE_DIVISOR).max(1),
        )
    }

    /// Executes the full multi-pass post-processing pipeline into `output_view`.
    pub fn execute(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        output_view: &wgpu::TextureView,
    ) {
        let options = PostProcessOptions {
            full_screen_gamma: self.full_screen_gamma,
            ..PostProcessOptions::default()
        };
        self.execute_with_options(encoder, queue, inputs, &options, output_view);
    }

    /// Executes the full multi-pass post-processing pipeline with an optional isolated HDR
    /// smoke-occluded fire/HE bloom texture (`fire_bloom_view`, P1-13).
    pub fn execute_with_fire_bloom(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        fire_bloom_view: Option<&wgpu::TextureView>,
        output_view: &wgpu::TextureView,
    ) {
        let options = PostProcessOptions {
            full_screen_gamma: self.full_screen_gamma,
            fire_bloom_view,
            reactive_fire_view: fire_bloom_view,
            reactive_smoke_view: None,
            smoke_mask_view: None,
            vm_depth_view: None,
        };
        self.execute_with_options(encoder, queue, inputs, &options, output_view);
    }

    /// Executes the full multi-pass post-processing pipeline with explicit [`PostProcessOptions`]
    /// (`full_screen_gamma` and optional isolated `fire_bloom_view`).
    pub fn execute_with_options(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        options: &PostProcessOptions<'_>,
        output_view: &wgpu::TextureView,
    ) {
        self.execute_with_options_and_motion(
            encoder,
            queue,
            inputs,
            options,
            output_view,
            |_, _| {},
        );
    }

    /// Executes the full multi-pass post-processing pipeline, invoking `draw_dynamic_motion` right
    /// after static-world motion vectors are written and before DLSS 4 / FSR 3.1 executes.
    pub fn execute_with_options_and_motion<F>(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        options: &PostProcessOptions<'_>,
        output_view: &wgpu::TextureView,
        draw_dynamic_motion: F,
    ) where
        F: FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView),
    {
        self.ensure_targets_internal(
            inputs.render_width,
            inputs.render_height,
            inputs.output_width,
            inputs.output_height,
        );

        let z_near = inputs.z_near.max(0.01);
        let z_far = inputs.z_far.max(z_near + 1.0);
        let one_minus_n_over_f = 1.0 - z_near / z_far;

        let (run_sao, ao_strength) =
            self.run_sao_pass(encoder, queue, inputs, z_near, one_minus_n_over_f);

        let expo = self.run_exposure_pass(encoder, queue, inputs);

        let bloom = self.run_bloom_pass(encoder, queue, inputs, options, &expo);

        let present_hdr_view = if self.prepare_fsr3(queue, inputs) {
            self.run_fsr3_pass(encoder, queue, inputs, options, draw_dynamic_motion)
        } else {
            self.run_fsr1_pass(encoder, queue, inputs)
        };

        let cmaa2 = inputs.quality.cmaa2_active();
        let composite_view = match &self.targets {
            Some(t) if cmaa2 => self.cmaa2.source_view(&self.device, t.out_w, t.out_h),
            _ => output_view.clone(),
        };
        self.run_composite_pass(
            encoder,
            queue,
            inputs,
            options,
            &composite_view,
            &present_hdr_view,
            z_near,
            z_far,
            one_minus_n_over_f,
            run_sao,
            ao_strength,
            &expo,
            &bloom,
        );
        if cmaa2 {
            self.cmaa2.encode(encoder, output_view);
        }
    }
}
