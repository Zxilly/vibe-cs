//! Multi-pass native CS2 post-processing stack (`wgpu` / Vulkan + DX12).
//!
//! Executes the full Source 2 post-processing pipeline in a single `CommandEncoder`:
//! 1. **SAO** (`sao.wgsl`): Half-resolution 11-tap Scalable Ambient Obscurance + 2-pass bilateral
//!    depth-aware blur (`Rg32Float`).
//! 2. **Auto-Exposure** (`exposure.wgsl`): 16×16 log-luminance histogram reduction (`Rgba32Uint`)
//!    with bounded shadow/highlight metering and EV-space temporal adaptation (`R32Float` ping-pong).
//! 3. **SourceBloom** (`bloom.wgsl`): 4-mip pyramid with Jimenez 13-tap 1/4-res downsample +
//!    threshold, separable 4-tap CS2 Gaussian blur per mip, and 9-tap tent / 4-corner upsample.
//! 4. **Spatial FSR 1** (`fsr1.wgsl`): Edge-Adaptive Spatial Upsampling (EASU, 12-tap Lanczos2) +
//!    Robust Contrast-Adaptive Sharpening (RCAS) in reversible compressed HDR space.
//! 5. **Composite** (`post.wgsl` `fs_composite`): Full-res bilateral SAO upsample, auto-exposure,
//!    add/screen/blur bloom composition, CS2 VPOST filmic tonemapping, 3D LUT trilinear color
//!    correction, view fade, and camera aperture letterboxing.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use vibe_cs_source_assets::{NativeBloom, NativeColorLut, NativeExposure, NativeTonemap};
use wgpu::util::DeviceExt;

use crate::{
    engine::{QualityLevel, RenderQuality},
    gpu::GpuContext,
    pipelines::{HDR_FORMAT, PostUniforms},
};

const BLOOM_MIP_COUNT: usize = 4;
const BLOOM_BASE_DIVISOR: u32 = 4;
const BLOOM_MIN_EXTENT: u32 = 16;
const EXPOSURE_TILE_SIZE: u32 = 16;
const ENGINE_EXPOSURE_FACTOR: f32 = 2.8;
/// Default display gamma matching `968dc392:scenePostProcess.ts::POST_PROCESS_CONFIG.defaultFullScreenGamma`.
pub const DEFAULT_FULL_SCREEN_GAMMA: f32 = 2.2;
const REFERENCE_GAMMA: f32 = 2.2;
const SAO_RADIUS: f32 = 24.0;
const SAO_BIAS: f32 = 0.55;
const SAO_SKY_DEPTH: f32 = 0.9999;
const SAO_DEPTH_KEY_SCALE: f32 = 2000.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SaoUniforms {
    depth_proj: [f32; 4],
    view_ray: [f32; 4],
    size_params: [f32; 4],
    blur_params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BloomUniforms {
    thresh_params: [f32; 4],
    exposure_params: [f32; 4],
    pass_params: [f32; 4],
    src_tint: [f32; 4],
    cur_tint: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ExposureUniforms {
    metering_bounds: [f32; 4],
    metering_flags: [f32; 4],
    adapt_params: [f32; 4],
    frame_params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Fsr1Uniforms {
    params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CompositeUniforms {
    bloom_uv: [f32; 4],
    bloom_weights: [f32; 4],
    exposure_info: [f32; 4],
    lut_info: [f32; 4],
    ao_info: [f32; 4],
    misc: [f32; 4],
    fade_color: [f32; 4],
}

/// Per-frame inputs consumed by [`PostProcessStack::execute`].
pub struct PostProcessInputs<'a> {
    /// Resolved single-sample linear HDR scene color (`Rgba16Float`, `render_width × render_height`).
    pub hdr_view: &'a wgpu::TextureView,
    /// Scene depth texture (`Depth32Float`, `render_width × render_height`, 1x or MSAA).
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
}

impl Default for PostProcessOptions<'_> {
    fn default() -> Self {
        Self {
            full_screen_gamma: DEFAULT_FULL_SCREEN_GAMMA,
            fire_bloom_view: None,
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

struct TexturePair {
    width: u32,
    height: u32,
    tex: wgpu::Texture,
    view: wgpu::TextureView,
}

impl TexturePair {
    fn new(
        device: &wgpu::Device,
        label: &str,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            width: w,
            height: h,
            tex,
            view,
        }
    }
}

struct BloomMipTargets {
    image: TexturePair,
    scratch: TexturePair,
}

struct PostTargets {
    render_w: u32,
    render_h: u32,
    out_w: u32,
    out_h: u32,
    sao_vis: TexturePair,
    sao_scratch: TexturePair,
    bloom_mips: [BloomMipTargets; BLOOM_MIP_COUNT],
    expo_tiles: TexturePair,
    expo_groups: TexturePair,
    fsr_easu: TexturePair,
    fsr_rcas: TexturePair,
}

struct LutGpu {
    size: u32,
    _tex: wgpu::Texture,
    view: wgpu::TextureView,
    has_lut: bool,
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
    expo_meter_bgl: wgpu::BindGroupLayout,
    expo_reduce_bgl: wgpu::BindGroupLayout,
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
    expo_meter_pipe: wgpu::RenderPipeline,
    expo_reduce_pipe: wgpu::RenderPipeline,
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
    fsr1_buf: wgpu::Buffer,
    post_g0_buf: wgpu::Buffer,
    comp_g1_buf: wgpu::Buffer,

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

    /// Creates a new [`PostProcessStack`] for a specific output `TextureFormat`.
    pub fn new_with_format(gpu: &GpuContext, output_format: wgpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();

        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("post-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_black_hdr = TexturePair::new(device, "post-fallback-black", 1, 1, HDR_FORMAT);
        let fallback_sao_white = create_init_rg32f(device, queue, "post-fallback-sao-white", [1.0, 0.0]);
        let expo_history = [
            create_init_r32f(device, queue, "post-expo-hist-0", 1.0),
            create_init_r32f(device, queue, "post-expo-hist-1", 1.0),
        ];
        let lut = create_identity_lut(device, queue);

        // Compile all WGSL shader modules (single-sample & MSAA depth variants where needed).
        let sao_body = include_str!("shaders/sao.wgsl");
        let sao_single_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sao-single-shader"),
            source: wgpu::ShaderSource::Wgsl(prepend_depth_helpers(1, false, sao_body).into()),
        });
        let sao_msaa_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sao-msaa-shader"),
            source: wgpu::ShaderSource::Wgsl(prepend_depth_helpers(1, true, sao_body).into()),
        });

        let bloom_body = include_str!("shaders/bloom.wgsl");
        let bloom_single_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bloom-single-shader"),
            source: wgpu::ShaderSource::Wgsl(prepend_depth_helpers(5, false, bloom_body).into()),
        });
        let bloom_msaa_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bloom-msaa-shader"),
            source: wgpu::ShaderSource::Wgsl(prepend_depth_helpers(5, true, bloom_body).into()),
        });

        let expo_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("exposure-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/exposure.wgsl").into()),
        });
        let fsr1_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fsr1-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/fsr1.wgsl").into()),
        });

        let post_body = include_str!("shaders/post.wgsl");
        let post_single_src = format!(
            "@group(0) @binding(3) var depth_tex: texture_depth_2d;\n\
             fn load_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             {post_body}"
        );
        let post_msaa_src = format!(
            "@group(0) @binding(3) var depth_tex: texture_depth_multisampled_2d;\n\
             fn load_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             {post_body}"
        );
        let post_single_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post-comp-single-shader"),
            source: wgpu::ShaderSource::Wgsl(post_single_src.into()),
        });
        let post_msaa_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post-comp-msaa-shader"),
            source: wgpu::ShaderSource::Wgsl(post_msaa_src.into()),
        });

        // Bind group layouts
        let ubo = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let tex2d = |binding: u32, filterable: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let tex2d_uint = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Uint,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let depth_entry = |binding: u32, multisampled: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        };
        let sampler_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };

        let sao_est_single_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sao-est-single-bgl"),
            entries: &[ubo(0), depth_entry(1, false)],
        });
        let sao_est_msaa_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sao-est-msaa-bgl"),
            entries: &[ubo(0), depth_entry(1, true)],
        });
        let sao_blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sao-blur-bgl"),
            entries: &[ubo(0), tex2d(2, false)],
        });

        let bloom_single_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom-single-bgl"),
            entries: &[ubo(0), tex2d(1, true), tex2d(3, false), sampler_entry(4), depth_entry(5, false)],
        });
        let bloom_msaa_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom-msaa-bgl"),
            entries: &[ubo(0), tex2d(1, true), tex2d(3, false), sampler_entry(4), depth_entry(5, true)],
        });
        let bloom_filter_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom-filter-bgl"),
            entries: &[ubo(0), tex2d(1, true), tex2d(2, true), sampler_entry(4)],
        });
        let fire_bloom_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-bloom-add-bgl"),
            entries: &[tex2d(1, true), sampler_entry(2)],
        });

        let expo_meter_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("expo-meter-bgl"),
            entries: &[ubo(0), tex2d(1, false)],
        });
        let expo_reduce_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("expo-reduce-bgl"),
            entries: &[ubo(0), tex2d_uint(2)],
        });
        let expo_adapt_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("expo-adapt-bgl"),
            entries: &[ubo(0), tex2d_uint(2), tex2d(3, false)],
        });

        let fsr1_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fsr1-bgl"),
            entries: &[ubo(0), tex2d(1, false)],
        });

        let comp_g0_single_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-comp-g0-single-bgl"),
            entries: &[ubo(0), tex2d(1, true), sampler_entry(2), depth_entry(3, false)],
        });
        let comp_g0_msaa_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-comp-g0-msaa-bgl"),
            entries: &[ubo(0), tex2d(1, true), sampler_entry(2), depth_entry(3, true)],
        });
        let comp_g1_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-comp-g1-bgl"),
            entries: &[
                ubo(0),
                tex2d(1, false),
                tex2d(2, true),
                tex2d(3, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                sampler_entry(5),
            ],
        });

        // Pipelines
        let sao_est_single_pipe = create_fs_pipeline(
            device,
            cache,
            "sao-est-single-pipe",
            &[Some(&sao_est_single_bgl)],
            &sao_single_mod,
            "fs_estimate",
            wgpu::TextureFormat::Rg32Float,
        );
        let sao_est_msaa_pipe = create_fs_pipeline(
            device,
            cache,
            "sao-est-msaa-pipe",
            &[Some(&sao_est_msaa_bgl)],
            &sao_msaa_mod,
            "fs_estimate",
            wgpu::TextureFormat::Rg32Float,
        );
        let sao_blur_pipe = create_fs_pipeline(
            device,
            cache,
            "sao-blur-pipe",
            &[Some(&sao_blur_bgl)],
            &sao_single_mod,
            "fs_blur",
            wgpu::TextureFormat::Rg32Float,
        );

        let bloom_thresh_single_pipe = create_fs_pipeline(
            device,
            cache,
            "bloom-thresh-single-pipe",
            &[Some(&bloom_single_bgl)],
            &bloom_single_mod,
            "fs_threshold",
            HDR_FORMAT,
        );
        let bloom_thresh_msaa_pipe = create_fs_pipeline(
            device,
            cache,
            "bloom-thresh-msaa-pipe",
            &[Some(&bloom_msaa_bgl)],
            &bloom_msaa_mod,
            "fs_threshold",
            HDR_FORMAT,
        );
        let bloom_down_pipe = create_fs_pipeline(
            device,
            cache,
            "bloom-down-pipe",
            &[Some(&bloom_filter_bgl)],
            &bloom_single_mod,
            "fs_downsample",
            HDR_FORMAT,
        );
        let bloom_blur_pipe = create_fs_pipeline(
            device,
            cache,
            "bloom-blur-pipe",
            &[Some(&bloom_filter_bgl)],
            &bloom_single_mod,
            "fs_blur",
            HDR_FORMAT,
        );
        let bloom_tent_pipe = create_fs_pipeline(
            device,
            cache,
            "bloom-tent-pipe",
            &[Some(&bloom_filter_bgl)],
            &bloom_single_mod,
            "fs_upsample_tent",
            HDR_FORMAT,
        );
        let bloom_final_pipe = create_fs_pipeline(
            device,
            cache,
            "bloom-final-pipe",
            &[Some(&bloom_filter_bgl)],
            &bloom_single_mod,
            "fs_upsample_final",
            HDR_FORMAT,
        );
        let fire_bloom_add_pipe = {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("fire-bloom-add-pl"),
                bind_group_layouts: &[Some(&fire_bloom_bgl)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("fire-bloom-add-pipe"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &post_single_mod,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &post_single_mod,
                    entry_point: Some("fs_add_fire_bloom"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(wgpu::BlendState {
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
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache,
            })
        };

        let expo_meter_pipe = create_fs_pipeline(
            device,
            cache,
            "expo-meter-pipe",
            &[Some(&expo_meter_bgl)],
            &expo_mod,
            "fs_meter",
            wgpu::TextureFormat::Rgba32Uint,
        );
        let expo_reduce_pipe = create_fs_pipeline(
            device,
            cache,
            "expo-reduce-pipe",
            &[Some(&expo_reduce_bgl)],
            &expo_mod,
            "fs_reduce",
            wgpu::TextureFormat::Rgba32Uint,
        );
        let expo_adapt_pipe = create_fs_pipeline(
            device,
            cache,
            "expo-adapt-pipe",
            &[Some(&expo_adapt_bgl)],
            &expo_mod,
            "fs_adapt",
            wgpu::TextureFormat::R32Float,
        );

        let fsr1_easu_pipe = create_fs_pipeline(
            device,
            cache,
            "fsr1-easu-pipe",
            &[Some(&fsr1_bgl)],
            &fsr1_mod,
            "fs_easu",
            HDR_FORMAT,
        );
        let fsr1_rcas_pipe = create_fs_pipeline(
            device,
            cache,
            "fsr1-rcas-pipe",
            &[Some(&fsr1_bgl)],
            &fsr1_mod,
            "fs_rcas",
            HDR_FORMAT,
        );

        let comp_single_pipe = create_fs_pipeline(
            device,
            cache,
            "post-comp-single-pipe",
            &[Some(&comp_g0_single_bgl), Some(&comp_g1_bgl)],
            &post_single_mod,
            "fs_composite",
            output_format,
        );
        let comp_msaa_pipe = create_fs_pipeline(
            device,
            cache,
            "post-comp-msaa-pipe",
            &[Some(&comp_g0_msaa_bgl), Some(&comp_g1_bgl)],
            &post_msaa_mod,
            "fs_composite",
            output_format,
        );

        // Allocate dedicated per-pass uniform buffers
        let make_ubo = |label: &str, bytes: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            })
        };
        let zero_sao = SaoUniforms::zeroed();
        let zero_bloom = BloomUniforms::zeroed();
        let zero_expo = ExposureUniforms::zeroed();
        let zero_fsr = Fsr1Uniforms::zeroed();
        let zero_post = PostUniforms::zeroed();
        let zero_comp = CompositeUniforms::zeroed();

        let sao_est_buf = make_ubo("sao-est-ubo", bytemuck::bytes_of(&zero_sao));
        let sao_blur_h_buf = make_ubo("sao-blur-h-ubo", bytemuck::bytes_of(&zero_sao));
        let sao_blur_v_buf = make_ubo("sao-blur-v-ubo", bytemuck::bytes_of(&zero_sao));
        let bloom_thresh_buf = make_ubo("bloom-thresh-ubo", bytemuck::bytes_of(&zero_bloom));
        let bloom_down_bufs = std::array::from_fn(|i| {
            make_ubo(&format!("bloom-down-ubo-{i}"), bytemuck::bytes_of(&zero_bloom))
        });
        let bloom_blur_h_bufs = std::array::from_fn(|i| {
            make_ubo(&format!("bloom-blur-h-ubo-{i}"), bytemuck::bytes_of(&zero_bloom))
        });
        let bloom_blur_v_bufs = std::array::from_fn(|i| {
            make_ubo(&format!("bloom-blur-v-ubo-{i}"), bytemuck::bytes_of(&zero_bloom))
        });
        let bloom_up_bufs = std::array::from_fn(|i| {
            make_ubo(&format!("bloom-up-ubo-{i}"), bytemuck::bytes_of(&zero_bloom))
        });
        let expo_buf = make_ubo("expo-ubo", bytemuck::bytes_of(&zero_expo));
        let fsr1_buf = make_ubo("fsr1-ubo", bytemuck::bytes_of(&zero_fsr));
        let post_g0_buf = make_ubo("post-g0-ubo", bytemuck::bytes_of(&zero_post));
        let comp_g1_buf = make_ubo("post-comp-g1-ubo", bytemuck::bytes_of(&zero_comp));

        gpu.persist_pipeline_cache();

        Self {
            device: Arc::clone(&gpu.device),
            output_format,
            linear_clamp,
            fallback_black_hdr,
            fallback_sao_white,
            expo_history,
            expo_history_index: 0,
            expo_initialized: false,
            lut,
            sao_est_single_bgl,
            sao_est_msaa_bgl,
            sao_blur_bgl,
            bloom_single_bgl,
            bloom_msaa_bgl,
            bloom_filter_bgl,
            fire_bloom_bgl,
            expo_meter_bgl,
            expo_reduce_bgl,
            expo_adapt_bgl,
            fsr1_bgl,
            comp_g0_single_bgl,
            comp_g0_msaa_bgl,
            comp_g1_bgl,
            sao_est_single_pipe,
            sao_est_msaa_pipe,
            sao_blur_pipe,
            bloom_thresh_single_pipe,
            bloom_thresh_msaa_pipe,
            bloom_down_pipe,
            bloom_blur_pipe,
            bloom_tent_pipe,
            bloom_final_pipe,
            fire_bloom_add_pipe,
            expo_meter_pipe,
            expo_reduce_pipe,
            expo_adapt_pipe,
            fsr1_easu_pipe,
            fsr1_rcas_pipe,
            comp_single_pipe,
            comp_msaa_pipe,
            full_screen_gamma: DEFAULT_FULL_SCREEN_GAMMA,
            sao_est_buf,
            sao_blur_h_buf,
            sao_blur_v_buf,
            bloom_thresh_buf,
            bloom_down_bufs,
            bloom_blur_h_bufs,
            bloom_blur_v_bufs,
            bloom_up_bufs,
            expo_buf,
            fsr1_buf,
            post_g0_buf,
            comp_g1_buf,
            targets: None,
        }
    }

    /// Uploads a map's 3D color-grading LUT (or resets to an identity LUT when `None`).
    /// Reads back the current GPU-adapted auto-exposure scalar (`expo_history`, R32Float 1x1).
    /// Diagnostics only: blocks on a device poll.
    pub fn read_adapted_exposure(&self, gpu: &GpuContext) -> f32 {
        let tex = &self.expo_history[self.expo_history_index].tex;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post-expo-readback"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(enc.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let value = match rx.recv() {
            Ok(Ok(())) => slice
                .get_mapped_range()
                .map_or(f32::NAN, |m| f32::from_le_bytes([m[0], m[1], m[2], m[3]])),
            _ => f32::NAN,
        };
        staging.unmap();
        value
    }

    pub fn upload_lut(&mut self, gpu: &GpuContext, lut: Option<&NativeColorLut>) {
        let Some(lut) = lut else {
            self.lut = create_identity_lut(&gpu.device, &gpu.queue);
            return;
        };
        let size = lut.size as u32;
        let expected = lut.size * lut.size * lut.size * 4;
        if size < 2 || lut.data.len() < expected {
            self.lut = create_identity_lut(&gpu.device, &gpu.queue);
            return;
        }
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("post-color-lut-3d"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        gpu.queue.write_texture(
            tex.as_image_copy(),
            &lut.data[..expected],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });
        self.lut = LutGpu {
            size,
            _tex: tex,
            view,
            has_lut: true,
        };
    }

    /// Resets auto-exposure temporal history so the next frame snaps immediately to metered EV.
    pub fn invalidate_exposure_history(&mut self) {
        self.expo_initialized = false;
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

    /// Allocates or resizes intermediate SAO, Bloom, Exposure, and FSR 1 offscreen targets.
    pub fn ensure_targets(
        &mut self,
        _gpu: &GpuContext,
        render_w: u32,
        render_h: u32,
        out_w: u32,
        out_h: u32,
    ) {
        self.ensure_targets_internal(render_w, render_h, out_w, out_h);
    }

    fn ensure_targets_internal(&mut self, render_w: u32, render_h: u32, out_w: u32, out_h: u32) {
        let rw = render_w.max(1);
        let rh = render_h.max(1);
        let ow = out_w.max(1);
        let oh = out_h.max(1);
        if let Some(t) = &self.targets
            && t.render_w == rw
            && t.render_h == rh
            && t.out_w == ow
            && t.out_h == oh
        {
            return;
        }
        let device = &self.device;
        let half_w = rw.div_ceil(2);
        let half_h = rh.div_ceil(2);
        let sao_vis = TexturePair::new(device, "post-sao-vis", half_w, half_h, wgpu::TextureFormat::Rg32Float);
        let sao_scratch = TexturePair::new(device, "post-sao-scratch", half_w, half_h, wgpu::TextureFormat::Rg32Float);

        let bloom_mips = std::array::from_fn(|level| {
            let div = BLOOM_BASE_DIVISOR << level;
            let mw = (rw / div).max(1);
            let mh = (rh / div).max(1);
            BloomMipTargets {
                image: TexturePair::new(device, &format!("post-bloom-mip-{level}"), mw, mh, HDR_FORMAT),
                scratch: TexturePair::new(device, &format!("post-bloom-scratch-{level}"), mw, mh, HDR_FORMAT),
            }
        });

        let tiles_w = rw.div_ceil(EXPOSURE_TILE_SIZE);
        let tiles_h = rh.div_ceil(EXPOSURE_TILE_SIZE);
        let groups_w = tiles_w.div_ceil(EXPOSURE_TILE_SIZE);
        let groups_h = tiles_h.div_ceil(EXPOSURE_TILE_SIZE);
        let expo_tiles = TexturePair::new(device, "post-expo-tiles", tiles_w, tiles_h, wgpu::TextureFormat::Rgba32Uint);
        let expo_groups = TexturePair::new(device, "post-expo-groups", groups_w, groups_h, wgpu::TextureFormat::Rgba32Uint);

        let fsr_easu = TexturePair::new(device, "post-fsr-easu", ow, oh, HDR_FORMAT);
        let fsr_rcas = TexturePair::new(device, "post-fsr-rcas", ow, oh, HDR_FORMAT);

        self.targets = Some(PostTargets {
            render_w: rw,
            render_h: rh,
            out_w: ow,
            out_h: oh,
            sao_vis,
            sao_scratch,
            bloom_mips,
            expo_tiles,
            expo_groups,
            fsr_easu,
            fsr_rcas,
        });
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
            fire_bloom_view: None,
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
        self.ensure_targets_internal(
            inputs.render_width,
            inputs.render_height,
            inputs.output_width,
            inputs.output_height,
        );
        let targets = self.targets.as_ref().expect("targets initialized");
        let device = &self.device;

        let z_near = inputs.z_near.max(0.01);
        let z_far = inputs.z_far.max(z_near + 1.0);
        let one_minus_n_over_f = 1.0 - z_near / z_far;

        // ── 1. Half-resolution SAO + Bilateral Depth-Aware Blur ──
        let ao_strength = inputs.quality.ao_level.ao_strength();
        let run_sao = inputs.quality.ao_level != QualityLevel::Off && ao_strength > 0.001;
        if run_sao {
            let cols = inputs.proj_matrix.to_cols_array_2d();
            let p00 = if cols[0][0].abs() > 1e-6 { cols[0][0] } else { 1.0 };
            let p11 = if cols[1][1].abs() > 1e-6 { cols[1][1] } else { 1.0 };
            let view_ray = [1.0 / p00, 1.0 / p11, cols[2][0] / p00, cols[2][1] / p11];
            let base_sao = SaoUniforms {
                depth_proj: [z_near, one_minus_n_over_f, SAO_RADIUS, SAO_BIAS],
                view_ray,
                size_params: [
                    targets.sao_vis.width as f32,
                    targets.sao_vis.height as f32,
                    1.0,
                    SAO_SKY_DEPTH,
                ],
                blur_params: [1.0, 0.0, SAO_DEPTH_KEY_SCALE, 0.0],
            };
            queue.write_buffer(&self.sao_est_buf, 0, bytemuck::bytes_of(&base_sao));
            queue.write_buffer(&self.sao_blur_h_buf, 0, bytemuck::bytes_of(&base_sao));
            let blur_v_u = SaoUniforms {
                blur_params: [0.0, 1.0, SAO_DEPTH_KEY_SCALE, 0.0],
                ..base_sao
            };
            queue.write_buffer(&self.sao_blur_v_buf, 0, bytemuck::bytes_of(&blur_v_u));

            let (est_bgl, est_pipe) = if inputs.depth_multisampled {
                (&self.sao_est_msaa_bgl, &self.sao_est_msaa_pipe)
            } else {
                (&self.sao_est_single_bgl, &self.sao_est_single_pipe)
            };
            let est_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sao-est-bg"),
                layout: est_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.sao_est_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.depth_view) },
                ],
            });
            run_fs_pass(encoder, "sao-estimate", &targets.sao_vis.view, est_pipe, &[&est_bg]);

            let blur_h_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sao-blur-h-bg"),
                layout: &self.sao_blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.sao_blur_h_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.sao_vis.view) },
                ],
            });
            run_fs_pass(encoder, "sao-blur-h", &targets.sao_scratch.view, &self.sao_blur_pipe, &[&blur_h_bg]);

            let blur_v_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sao-blur-v-bg"),
                layout: &self.sao_blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.sao_blur_v_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.sao_scratch.view) },
                ],
            });
            run_fs_pass(encoder, "sao-blur-v", &targets.sao_vis.view, &self.sao_blur_pipe, &[&blur_v_bg]);
        }

        // ── 2. Auto-Exposure Histogram & Temporal Adaptation ──
        let use_auto_exposure = inputs.exposure.enabled && inputs.exposure.max > inputs.exposure.min;
        let user_bias = inputs.quality.exposure_bias.clamp(0.1, 8.0);
        let map_bias_scale = inputs.exposure.bias_scale.max(1e-4);
        // Apply user exposure_bias once through bias_scale while keeping tone_range.y fixed at 2.8 (P2-2).
        let bias_scale = map_bias_scale * user_bias;
        let fixed_exposure = inputs.tonemap.scale / (ENGINE_EXPOSURE_FACTOR * map_bias_scale);
        let active_expo_idx = if use_auto_exposure {
            let reset = !self.expo_initialized || inputs.reset_history || inputs.dt_seconds < 0.0;
            let src_idx = self.expo_history_index;
            let dst_idx = 1 - src_idx;

            let (bounded, m_bounds, m_bias) = match inputs.exposure.metering {
                Some(m) => {
                    let sh = m.min_shadow_lum >= 0.0 && m.max_shadow_lum > m.min_shadow_lum;
                    let hi = m.min_highlight_lum >= 0.0 && m.max_highlight_lum > m.min_highlight_lum;
                    (
                        sh || hi,
                        [
                            if sh { m.max_shadow_lum } else { 0.0 },
                            if sh { 1.0 / (m.max_shadow_lum - m.min_shadow_lum) } else { 0.0 },
                            if hi { m.min_highlight_lum } else { 0.0 },
                            if hi { 1.0 / (m.max_highlight_lum - m.min_highlight_lum) } else { 0.0 },
                        ],
                        [
                            if sh { m.exposure_bias_shadows } else { 0.0 },
                            if hi { m.exposure_bias_highlights } else { 0.0 },
                        ],
                    )
                }
                None => (false, [0.0; 4], [0.0; 2]),
            };

            let expo_u = ExposureUniforms {
                metering_bounds: m_bounds,
                metering_flags: [
                    m_bias[0],
                    m_bias[1],
                    if bounded { 1.0 } else { 0.0 },
                    if reset { 1.0 } else { 0.0 },
                ],
                adapt_params: [
                    inputs.exposure.min.max(1e-4),
                    inputs.exposure.max.max(inputs.exposure.min + 1e-4),
                    inputs.exposure.speed_up.max(0.0),
                    inputs.exposure.speed_down.max(0.0),
                ],
                frame_params: [
                    inputs.exposure.compensation.max(1e-4),
                    if reset { 0.0 } else { inputs.dt_seconds.max(0.0) },
                    (targets.render_w * targets.render_h) as f32,
                    0.0,
                ],
            };
            queue.write_buffer(&self.expo_buf, 0, bytemuck::bytes_of(&expo_u));

            let meter_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("expo-meter-bg"),
                layout: &self.expo_meter_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.expo_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.hdr_view) },
                ],
            });
            run_fs_pass(encoder, "expo-meter", &targets.expo_tiles.view, &self.expo_meter_pipe, &[&meter_bg]);

            let reduce_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("expo-reduce-bg"),
                layout: &self.expo_reduce_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.expo_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.expo_tiles.view) },
                ],
            });
            run_fs_pass(encoder, "expo-reduce", &targets.expo_groups.view, &self.expo_reduce_pipe, &[&reduce_bg]);

            let adapt_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("expo-adapt-bg"),
                layout: &self.expo_adapt_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.expo_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.expo_groups.view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.expo_history[src_idx].view) },
                ],
            });
            run_fs_pass(encoder, "expo-adapt", &self.expo_history[dst_idx].view, &self.expo_adapt_pipe, &[&adapt_bg]);

            self.expo_history_index = dst_idx;
            self.expo_initialized = true;
            dst_idx
        } else {
            self.expo_history_index
        };

        // ── 3. 4-Mip SourceBloom Pyramid (+ optional isolated smoke-occluded fire bloom) ──
        let has_fire_bloom = options.fire_bloom_view.is_some();
        let has_map_bloom = inputs.bloom.is_some();
        let bloom_settings = inputs.bloom.unwrap_or(NativeBloom {
            add_strength: if has_fire_bloom { 1.0 } else { 0.25 },
            screen_strength: 0.0,
            blur_strength: 0.0,
            threshold: 1.05,
            threshold_width: 1.661,
            skybox_strength: Some(1.0),
            start_value: None,
            blend_mode: Some(0),
            weights: [0.2; 5],
            tints: [[1.0; 3]; 5],
        });
        let (add_s, screen_s, blur_s) = bloom_strengths(&bloom_settings);
        let strongest_bloom = add_s.max(screen_s).max(blur_s);
        let scene_bloom_strength = if inputs.quality.bloom_enabled && (has_map_bloom || !has_fire_bloom) {
            strongest_bloom
        } else {
            0.0
        };
        let first_mip = &targets.bloom_mips[0];
        let mip_big_enough = first_mip.image.width >= BLOOM_MIN_EXTENT
            && first_mip.image.height >= BLOOM_MIN_EXTENT;
        let run_bloom = mip_big_enough
            && ((inputs.quality.bloom_enabled && strongest_bloom > 1e-5) || has_fire_bloom);

        if run_bloom {
            let sky_s = bloom_settings.skybox_strength.unwrap_or(1.0).max(0.0);
            let thresh_u = BloomUniforms {
                thresh_params: [
                    bloom_settings.threshold,
                    bloom_settings.threshold_width.max(0.0001),
                    scene_bloom_strength,
                    sky_s,
                ],
                exposure_params: [
                    fixed_exposure,
                    bias_scale,
                    if use_auto_exposure { 1.0 } else { 0.0 },
                    if (sky_s - 1.0).abs() > 1e-4 { 1.0 } else { 0.0 },
                ],
                pass_params: [0.0, 0.0, first_mip.image.width as f32, first_mip.image.height as f32],
                src_tint: [1.0; 4],
                cur_tint: [1.0; 4],
            };
            queue.write_buffer(&self.bloom_thresh_buf, 0, bytemuck::bytes_of(&thresh_u));

            let (b_bgl, b_pipe) = if inputs.depth_multisampled {
                (&self.bloom_msaa_bgl, &self.bloom_thresh_msaa_pipe)
            } else {
                (&self.bloom_single_bgl, &self.bloom_thresh_single_pipe)
            };
            let thresh_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom-thresh-bg"),
                layout: b_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.bloom_thresh_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.hdr_view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.expo_history[active_expo_idx].view) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(inputs.depth_view) },
                ],
            });
            run_fs_pass(encoder, "bloom-threshold", &first_mip.image.view, b_pipe, &[&thresh_bg]);

            // Composite isolated smoke-occluded fire/HE bloom radiance additively into mip 0
            // before the 4-mip Gaussian blur & tent upsample chain (`968dc392:sourceBloom.ts`).
            if let Some(fire_view) = options.fire_bloom_view {
                let fire_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fire-bloom-add-bg"),
                    layout: &self.fire_bloom_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(fire_view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                run_additive_fs_pass(
                    encoder,
                    "bloom-add-fire",
                    &first_mip.image.view,
                    &self.fire_bloom_add_pipe,
                    &[&fire_bg],
                );
            }

            // Downsample + separable Gaussian blur per mip
            for level in 0..BLOOM_MIP_COUNT {
                if level > 0 {
                    let prev_view = &targets.bloom_mips[level - 1].image.view;
                    let down_u = BloomUniforms::zeroed();
                    queue.write_buffer(&self.bloom_down_bufs[level - 1], 0, bytemuck::bytes_of(&down_u));
                    let down_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("bloom-down-bg"),
                        layout: &self.bloom_filter_bgl,
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: self.bloom_down_bufs[level - 1].as_entire_binding() },
                            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(prev_view) },
                            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view) },
                            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                        ],
                    });
                    run_fs_pass(
                        encoder,
                        "bloom-downsample",
                        &targets.bloom_mips[level].image.view,
                        &self.bloom_down_pipe,
                        &[&down_bg],
                    );
                }

                let blur_h_u = BloomUniforms {
                    pass_params: [1.0, 0.0, 0.0, 0.0],
                    ..BloomUniforms::zeroed()
                };
                let blur_v_u = BloomUniforms {
                    pass_params: [0.0, 1.0, 0.0, 0.0],
                    ..BloomUniforms::zeroed()
                };
                queue.write_buffer(&self.bloom_blur_h_bufs[level], 0, bytemuck::bytes_of(&blur_h_u));
                queue.write_buffer(&self.bloom_blur_v_bufs[level], 0, bytemuck::bytes_of(&blur_v_u));

                let blur_h_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom-blur-h-bg"),
                    layout: &self.bloom_filter_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.bloom_blur_h_bufs[level].as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&targets.bloom_mips[level].image.view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                run_fs_pass(
                    encoder,
                    "bloom-blur-h",
                    &targets.bloom_mips[level].scratch.view,
                    &self.bloom_blur_pipe,
                    &[&blur_h_bg],
                );

                let blur_v_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom-blur-v-bg"),
                    layout: &self.bloom_filter_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.bloom_blur_v_bufs[level].as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&targets.bloom_mips[level].scratch.view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                run_fs_pass(
                    encoder,
                    "bloom-blur-v",
                    &targets.bloom_mips[level].image.view,
                    &self.bloom_blur_pipe,
                    &[&blur_v_bg],
                );
            }

            // Tent upsample pyramid: level 2 -> 1 -> 0 (final 4-corner)
            let top_mip = BLOOM_MIP_COUNT - 1;
            let first_up = top_mip - 1;
            for level in (0..=first_up).rev() {
                let src_view = if level == first_up {
                    &targets.bloom_mips[top_mip].image.view
                } else {
                    &targets.bloom_mips[level + 1].scratch.view
                };
                let mip = &targets.bloom_mips[level];
                let src_tint = if level == first_up {
                    weighted_tint(&bloom_settings, BLOOM_MIP_COUNT)
                } else {
                    [1.0, 1.0, 1.0, 0.0]
                };
                let mut cur_tint = weighted_tint(&bloom_settings, level + 1);
                if level == 0 {
                    let t0 = weighted_tint(&bloom_settings, 0);
                    cur_tint[0] += t0[0];
                    cur_tint[1] += t0[1];
                    cur_tint[2] += t0[2];
                }
                let up_u = BloomUniforms {
                    pass_params: [0.0, 0.0, mip.image.width as f32, mip.image.height as f32],
                    src_tint,
                    cur_tint,
                    ..BloomUniforms::zeroed()
                };
                queue.write_buffer(&self.bloom_up_bufs[level], 0, bytemuck::bytes_of(&up_u));
                let up_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom-up-bg"),
                    layout: &self.bloom_filter_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.bloom_up_bufs[level].as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(src_view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&mip.image.view) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                let pipe = if level == 0 {
                    &self.bloom_final_pipe
                } else {
                    &self.bloom_tent_pipe
                };
                run_fs_pass(encoder, "bloom-upsample", &mip.scratch.view, pipe, &[&up_bg]);
            }
        }

        // ── 4. Spatial FSR 1 (EASU + RCAS) ──
        let needs_upscale = targets.render_w != targets.out_w || targets.render_h != targets.out_h;
        let sharpness = inputs.quality.fsr_sharpness.clamp(0.0, 1.0);
        let run_fsr = needs_upscale || sharpness > 0.01;
        let present_hdr_view: &wgpu::TextureView = if run_fsr {
            let fsr_u = Fsr1Uniforms {
                params: [sharpness, 0.0, 0.0, 0.0],
            };
            queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&fsr_u));

            let rcas_input_view = if needs_upscale {
                let easu_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fsr1-easu-bg"),
                    layout: &self.fsr1_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.fsr1_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.hdr_view) },
                    ],
                });
                run_fs_pass(encoder, "fsr1-easu", &targets.fsr_easu.view, &self.fsr1_easu_pipe, &[&easu_bg]);
                &targets.fsr_easu.view
            } else {
                inputs.hdr_view
            };

            if sharpness > 0.01 {
                let rcas_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fsr1-rcas-bg"),
                    layout: &self.fsr1_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.fsr1_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(rcas_input_view) },
                    ],
                });
                run_fs_pass(encoder, "fsr1-rcas", &targets.fsr_rcas.view, &self.fsr1_rcas_pipe, &[&rcas_bg]);
                &targets.fsr_rcas.view
            } else {
                rcas_input_view
            }
        } else {
            inputs.hdr_view
        };

        // ── 5. Final Composite (SAO + Exposure + Bloom + Filmic Tonemap + 3D LUT + Letterbox) ──
        let post_g0 = PostUniforms {
            tone_curve: [
                inputs.tonemap.p,
                inputs.tonemap.q,
                inputs.tonemap.r,
                inputs.tonemap.s,
            ],
            tone_range: [
                inputs.tonemap.u,
                ENGINE_EXPOSURE_FACTOR,
                inputs.tonemap.white,
                inputs.tonemap.gain,
            ],
            aperture: inputs.aperture,
            post_flags: [
                if inputs.letterbox_enabled { 1.0 } else { 0.0 },
                z_near,
                z_far,
                0.0,
            ],
            proj_info: [targets.out_w as f32, targets.out_h as f32, 1.0, 1.0],
            effect_params: [0.0; 4],
        };
        queue.write_buffer(&self.post_g0_buf, 0, bytemuck::bytes_of(&post_g0));

        let (norm_add, norm_screen, norm_blur) = if strongest_bloom >= 1e-5 {
            (
                add_s / strongest_bloom,
                screen_s / strongest_bloom,
                blur_s / strongest_bloom,
            )
        } else {
            (1.0, 0.0, 0.0)
        };
        let bw = first_mip.image.width as f32;
        let bh = first_mip.image.height as f32;
        let rw_f = targets.render_w as f32;
        let rh_f = targets.render_h as f32;
        let bloom_uv = [
            rw_f / (BLOOM_BASE_DIVISOR as f32 * bw),
            rh_f / (BLOOM_BASE_DIVISOR as f32 * bh),
            ((BLOOM_BASE_DIVISOR as f32 * bw - 2.0) / rw_f).clamp(0.0, 1.0),
            ((BLOOM_BASE_DIVISOR as f32 * bh - 2.0) / rh_f).clamp(0.0, 1.0),
        ];

        let lut_scale = if self.lut.has_lut {
            (self.lut.size - 1) as f32 / self.lut.size as f32
        } else {
            0.0
        };
        let lut_offset = if self.lut.has_lut {
            0.5 / self.lut.size as f32
        } else {
            0.5
        };

        let gamma = if options.full_screen_gamma.is_finite() && options.full_screen_gamma > 0.05 {
            options.full_screen_gamma
        } else {
            DEFAULT_FULL_SCREEN_GAMMA
        };
        let gamma_ratio = gamma / REFERENCE_GAMMA;

        let comp_g1 = CompositeUniforms {
            bloom_uv,
            bloom_weights: [norm_add, norm_screen, norm_blur, if run_bloom { blur_s } else { 0.0 }],
            exposure_info: [
                fixed_exposure,
                bias_scale,
                if use_auto_exposure { 1.0 } else { 0.0 },
                if run_bloom { 1.0 } else { 0.0 },
            ],
            lut_info: [
                lut_scale,
                lut_offset,
                inputs.color_correction_default_weight.clamp(0.0, 1.0),
                if self.lut.has_lut { 1.0 } else { 0.0 },
            ],
            ao_info: [
                z_near,
                one_minus_n_over_f,
                if run_sao { ao_strength } else { 0.0 },
                SAO_DEPTH_KEY_SCALE,
            ],
            misc: [rw_f, rh_f, gamma_ratio, inputs.fade_mode],
            fade_color: inputs.fade_color,
        };
        queue.write_buffer(&self.comp_g1_buf, 0, bytemuck::bytes_of(&comp_g1));

        let (g0_bgl, comp_pipe) = if inputs.depth_multisampled {
            (&self.comp_g0_msaa_bgl, &self.comp_msaa_pipe)
        } else {
            (&self.comp_g0_single_bgl, &self.comp_single_pipe)
        };
        let comp_g0_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post-comp-g0-bg"),
            layout: g0_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.post_g0_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(present_hdr_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(inputs.depth_view) },
            ],
        });

        let sao_view = if run_sao {
            &targets.sao_vis.view
        } else {
            &self.fallback_sao_white.view
        };
        let bloom_view = if run_bloom {
            &first_mip.scratch.view
        } else {
            &self.fallback_black_hdr.view
        };
        let comp_g1_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post-comp-g1-bg"),
            layout: &self.comp_g1_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.comp_g1_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(sao_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(bloom_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.expo_history[active_expo_idx].view) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&self.lut.view) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
            ],
        });

        run_fs_pass(
            encoder,
            "post-composite",
            output_view,
            comp_pipe,
            &[&comp_g0_bg, &comp_g1_bg],
        );
    }
}

fn bloom_strengths(bloom: &NativeBloom) -> (f32, f32, f32) {
    match bloom.blend_mode {
        Some(0) => (bloom.add_strength, 0.0, 0.0),
        Some(1) => (0.0, bloom.screen_strength, 0.0),
        Some(2) => (0.0, 0.0, bloom.blur_strength),
        _ => (bloom.add_strength, bloom.screen_strength, bloom.blur_strength),
    }
}

fn weighted_tint(bloom: &NativeBloom, idx: usize) -> [f32; 4] {
    let i = idx.min(4);
    let w = bloom.weights[i];
    let t = bloom.tints[i];
    [t[0] * w, t[1] * w, t[2] * w, 0.0]
}

fn prepend_depth_helpers(binding: u32, multisampled: bool, body: &str) -> String {
    if multisampled {
        format!(
            "@group(0) @binding({binding}) var depth_tex: texture_depth_multisampled_2d;\n\
             fn load_depth_texel(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             fn depth_dims() -> vec2<i32> {{ return vec2<i32>(textureDimensions(depth_tex)); }}\n\
             {body}"
        )
    } else {
        format!(
            "@group(0) @binding({binding}) var depth_tex: texture_depth_2d;\n\
             fn load_depth_texel(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             fn depth_dims() -> vec2<i32> {{ return vec2<i32>(textureDimensions(depth_tex, 0)); }}\n\
             {body}"
        )
    }
}

fn create_fs_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    label: &str,
    bind_group_layouts: &[Option<&wgpu::BindGroupLayout>],
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    target_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(&format!("{label}-pl")),
        bind_group_layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    })
}

fn run_fs_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target_view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_groups: &[&wgpu::BindGroup],
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    for (i, bg) in bind_groups.iter().enumerate() {
        pass.set_bind_group(i as u32, *bg, &[]);
    }
    pass.draw(0..3, 0..1);
}

fn run_additive_fs_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target_view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_groups: &[&wgpu::BindGroup],
) {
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
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    for (i, bg) in bind_groups.iter().enumerate() {
        pass.set_bind_group(i as u32, *bg, &[]);
    }
    pass.draw(0..3, 0..1);
}

fn create_init_r32f(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, value: f32) -> TexturePair {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::bytes_of(&value),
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
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    TexturePair {
        width: 1,
        height: 1,
        tex,
        view,
    }
}

fn create_init_rg32f(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    value: [f32; 2],
) -> TexturePair {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rg32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::bytes_of(&value),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    TexturePair {
        width: 1,
        height: 1,
        tex,
        view,
    }
}

fn create_identity_lut(device: &wgpu::Device, queue: &wgpu::Queue) -> LutGpu {
    let size = 2u32;
    let mut data = Vec::with_capacity((size * size * size * 4) as usize);
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                data.push((r * 255) as u8);
                data.push((g * 255) as u8);
                data.push((b * 255) as u8);
                data.push(255);
            }
        }
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("post-identity-lut-3d"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size * 4),
            rows_per_image: Some(size),
        },
        wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    });
    LutGpu {
        size,
        _tex: tex,
        view,
        has_lut: false,
    }
}

#[cfg(test)]
mod tests {
    use vibe_cs_source_assets::{NativeBloom, NativeColorLut, NativeExposure, NativeExposureMetering, NativeTonemap};

    use super::*;
    use crate::pipelines::DEPTH_FORMAT;

    fn sample_tonemap() -> NativeTonemap {
        NativeTonemap {
            p: 1.0,
            q: 0.22,
            r: 1.0,
            s: 0.30,
            u: 0.06,
            scale: 2.8,
            white: 11.2,
            gain: 1.08,
        }
    }

    fn sample_exposure(enabled: bool) -> NativeExposure {
        NativeExposure {
            enabled,
            min: 0.25,
            max: 4.0,
            speed_up: 3.0,
            speed_down: 1.5,
            bias_scale: 1.0,
            compensation: 1.0,
            metering: Some(NativeExposureMetering {
                min_shadow_lum: 0.02,
                max_shadow_lum: 0.08,
                min_highlight_lum: 1.5,
                max_highlight_lum: 4.0,
                exposure_bias_shadows: -0.25,
                exposure_bias_highlights: 0.25,
            }),
        }
    }

    fn readback_rgba8(gpu: &GpuContext, tex: &wgpu::Texture, w: u32, h: u32) -> Vec<u8> {
        let padded_bpr = (w * 4).div_ceil(256) * 256;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post-test-staging"),
            size: u64::from(padded_bpr * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(enc.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().expect("map recv").expect("map ok");
        let mapped = slice.get_mapped_range().expect("mapped range");
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h as usize {
            let start = row * padded_bpr as usize;
            out.extend_from_slice(&mapped[start..start + (w as usize) * 4]);
        }
        drop(mapped);
        staging.unmap();
        out
    }

    #[test]
    fn post_process_stack_compiles_and_executes_all_passes_on_vulkan() {
        let gpu = GpuContext::new(None).expect("gpu context");
        let mut stack = PostProcessStack::new(&gpu);

        // Upload a synthetic 16^3 warm color-grading LUT
        let lut_size = 16usize;
        let mut lut_data = Vec::with_capacity(lut_size * lut_size * lut_size * 4);
        for b in 0..lut_size {
            for g in 0..lut_size {
                for r in 0..lut_size {
                    let rf = (r as f32 / (lut_size - 1) as f32 * 255.0).round() as u8;
                    let gf = (g as f32 / (lut_size - 1) as f32 * 240.0).round() as u8;
                    let bf = (b as f32 / (lut_size - 1) as f32 * 220.0).round() as u8;
                    lut_data.extend_from_slice(&[rf, gf, bf, 255]);
                }
            }
        }
        stack.upload_lut(&gpu, Some(&NativeColorLut { size: lut_size, data: lut_data }));

        // Render resolution 160x90 -> Output resolution 320x180 (exercises FSR 1 EASU + RCAS + SAO + Bloom + Exposure + LUT + Letterbox)
        let (rw, rh, ow, oh) = (160u32, 90u32, 320u32, 180u32);
        stack.ensure_targets(&gpu, rw, rh, ow, oh);

        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-hdr"),
            size: wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-depth"),
            size: wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let out_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-out"),
            size: wgpu::Extent3d { width: ow, height: oh, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());

        // Clear HDR to bright mid-tone linear color (0.8, 0.5, 0.3) and depth to 0.5
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let _clear_pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-clear-hdr"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.8, g: 0.5, b: 0.3, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.5),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }

        let proj = crate::camera::perspective_rh(68.0_f32.to_radians(), 16.0 / 9.0, 2.0, 20_000.0);
        let inputs = PostProcessInputs {
            hdr_view: &hdr_view,
            depth_view: &depth_view,
            depth_multisampled: false,
            render_width: rw,
            render_height: rh,
            output_width: ow,
            output_height: oh,
            z_near: 2.0,
            z_far: 20_000.0,
            proj_matrix: proj,
            tonemap: sample_tonemap(),
            exposure: sample_exposure(true),
            bloom: Some(NativeBloom {
                add_strength: 0.35,
                screen_strength: 0.0,
                blur_strength: 0.0,
                threshold: 0.4,
                threshold_width: 0.5,
                skybox_strength: Some(0.5),
                start_value: None,
                blend_mode: Some(0),
                weights: [0.2; 5],
                tints: [[1.0; 3]; 5],
            }),
            quality: RenderQuality {
                ao_level: QualityLevel::High,
                bloom_enabled: true,
                ..RenderQuality::default()
            },
            aperture: [0.0, 0.1, 1.0, 0.9],
            letterbox_enabled: true,
            dt_seconds: 0.016,
            reset_history: true,
            fade_color: [0.0; 4],
            fade_mode: 0.0,
            color_correction_default_weight: 0.0,
        };

        stack.execute(&mut enc, &gpu.queue, &inputs, &out_view);
        gpu.queue.submit(Some(enc.finish()));

        // Run a second frame to test temporal EV adaptation path (reset_history = false)
        let mut enc2 = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let inputs2 = PostProcessInputs {
            reset_history: false,
            ..inputs
        };
        stack.execute(&mut enc2, &gpu.queue, &inputs2, &out_view);
        gpu.queue.submit(Some(enc2.finish()));

        let pixels = readback_rgba8(&gpu, &out_tex, ow, oh);
        // Top row (y = 0) should be letterboxed black (0, 0, 0, 255)
        assert_eq!(&pixels[0..4], &[0, 0, 0, 255], "letterbox top bar must be black");
        // Center pixel should be non-black warm graded output (R > G > B)
        let center_idx = ((oh / 2) * ow + (ow / 2)) as usize * 4;
        let center = &pixels[center_idx..center_idx + 4];
        assert!(center[0] > 40 && center[0] > center[1] && center[1] > center[2], "unexpected center pixel {center:?}");

        // Also exercise the MSAA depth path (`depth_multisampled = true`) when GPU supports 4x MSAA!
        let msaa = gpu.resolve_sample_count(4);
        if msaa > 1 {
            let msaa_depth = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("test-depth-msaa"),
                size: wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: msaa,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let msaa_depth_view = msaa_depth.create_view(&wgpu::TextureViewDescriptor::default());
            let mut enc_m = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let _clear = enc_m.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("test-clear-msaa-depth"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &msaa_depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.5),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            }
            let inputs_m = PostProcessInputs {
                depth_view: &msaa_depth_view,
                depth_multisampled: true,
                reset_history: false,
                ..inputs
            };
            stack.execute(&mut enc_m, &gpu.queue, &inputs_m, &out_view);
            gpu.queue.submit(Some(enc_m.finish()));
            let _ = gpu.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
        }
    }

    #[test]
    fn post_process_gamma_fire_bloom_and_single_exposure_bias_verify_on_vulkan() {
        // P2-7: Confirm RenderQuality::default() matches baseline SPATIAL_FSR1_CONFIG.defaultSharpness (0.2).
        assert!((RenderQuality::default().fsr_sharpness - 0.2).abs() < 1e-6);
        // P2-3: Confirm legacy dead fs_main / compute_ssao were removed from post.wgsl.
        let post_wgsl = include_str!("shaders/post.wgsl");
        assert!(!post_wgsl.contains("fn fs_main("));
        assert!(!post_wgsl.contains("fn compute_ssao("));

        let gpu = GpuContext::new(None).expect("gpu context");
        let mut stack = PostProcessStack::new(&gpu);
        assert!((stack.full_screen_gamma() - DEFAULT_FULL_SCREEN_GAMMA).abs() < 1e-6);

        let (rw, rh) = (128u32, 128u32);
        let make_hdr = |label: &str, w: u32, h: u32| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let hdr_tex = make_hdr("test-gamma-hdr", rw, rh);
        let (fw, fh) = PostProcessStack::fire_bloom_target_size(rw, rh);
        let fire_bloom_tex = make_hdr("test-fire-bloom-hdr", fw, fh);
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-gamma-depth"),
            size: wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let out_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-gamma-out"),
            size: wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let fire_view = fire_bloom_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let clear_color_depth = |color: wgpu::Color, fire: wgpu::Color| {
            let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let _p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear-hdr"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &hdr_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(color), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.5), store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
            }
            {
                let _p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear-fire-bloom"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &fire_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(fire), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
            }
            gpu.queue.submit(Some(enc.finish()));
        };

        let proj = crate::camera::perspective_rh(68.0_f32.to_radians(), 1.0, 2.0, 20_000.0);
        let base_inputs = PostProcessInputs {
            hdr_view: &hdr_view,
            depth_view: &depth_view,
            depth_multisampled: false,
            render_width: rw,
            render_height: rh,
            output_width: rw,
            output_height: rh,
            z_near: 2.0,
            z_far: 20_000.0,
            proj_matrix: proj,
            tonemap: sample_tonemap(),
            exposure: sample_exposure(false),
            bloom: None,
            quality: RenderQuality {
                ao_level: QualityLevel::Off,
                bloom_enabled: false,
                fsr_sharpness: 0.0,
                exposure_bias: 1.0,
                ..RenderQuality::default()
            },
            aperture: [0.0, 0.0, 1.0, 1.0],
            letterbox_enabled: false,
            dt_seconds: 0.016,
            reset_history: true,
            fade_color: [0.0; 4],
            fade_mode: 0.0,
            color_correction_default_weight: 0.0,
        };

        let run_center_rgb = |stack: &mut PostProcessStack,
                              inputs: &PostProcessInputs<'_>,
                              opts: &PostProcessOptions<'_>|
         -> [u8; 3] {
            let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            stack.execute_with_options(&mut enc, &gpu.queue, inputs, opts, &out_view);
            gpu.queue.submit(Some(enc.finish()));
            let px = readback_rgba8(&gpu, &out_tex, rw, rh);
            let idx = ((rh / 2) * rw + (rw / 2)) as usize * 4;
            [px[idx], px[idx + 1], px[idx + 2]]
        };

        // 1. P2-1: `full_screen_gamma` scales display output via `pow(display, gamma / 2.2)`.
        clear_color_depth(
            wgpu::Color { r: 0.04, g: 0.04, b: 0.04, a: 1.0 },
            wgpu::Color::BLACK,
        );
        let mid_default = run_center_rgb(&mut stack, &base_inputs, &PostProcessOptions::default());
        let mid_bright = run_center_rgb(
            &mut stack,
            &base_inputs,
            &PostProcessOptions { full_screen_gamma: 1.2, fire_bloom_view: None },
        );
        let mid_dark = run_center_rgb(
            &mut stack,
            &base_inputs,
            &PostProcessOptions { full_screen_gamma: 3.4, fire_bloom_view: None },
        );
        assert!(
            mid_bright[0] > mid_default[0] + 15 && mid_default[0] > mid_dark[0] + 15,
            "full_screen_gamma must shift mid-tone luminance (bright={mid_bright:?}, default={mid_default:?}, dark={mid_dark:?})"
        );

        // 2. P1-13: Isolated smoke-occluded `fire_bloom_view` injects warm fire glow into a dark scene!
        clear_color_depth(
            wgpu::Color::BLACK,
            wgpu::Color { r: 0.40, g: 0.14, b: 0.02, a: 1.0 },
        );
        let no_fire = run_center_rgb(&mut stack, &base_inputs, &PostProcessOptions::default());
        let with_fire = run_center_rgb(
            &mut stack,
            &base_inputs,
            &PostProcessOptions {
                full_screen_gamma: DEFAULT_FULL_SCREEN_GAMMA,
                fire_bloom_view: Some(&fire_view),
            },
        );
        assert_eq!(no_fire, [0, 0, 0], "dark scene without fire bloom must be black");
        assert!(
            with_fire[0] > 80 && with_fire[0] > with_fire[1] && with_fire[1] > with_fire[2],
            "isolated fire_bloom_view must composite warm orange bloom glow, got {with_fire:?}"
        );

        // 3. P2-2: Verify `exposure_bias = 2.0` matches doubling scene HDR once (never squared by tone_range).
        clear_color_depth(
            wgpu::Color { r: 0.12, g: 0.12, b: 0.12, a: 1.0 },
            wgpu::Color::BLACK,
        );
        let biased_inputs = PostProcessInputs {
            quality: RenderQuality {
                exposure_bias: 2.0,
                ..base_inputs.quality
            },
            ..base_inputs
        };
        let biased_rgb = run_center_rgb(&mut stack, &biased_inputs, &PostProcessOptions::default());

        clear_color_depth(
            wgpu::Color { r: 0.24, g: 0.24, b: 0.24, a: 1.0 },
            wgpu::Color::BLACK,
        );
        let doubled_hdr_rgb = run_center_rgb(&mut stack, &base_inputs, &PostProcessOptions::default());
        assert!(
            (i32::from(biased_rgb[0]) - i32::from(doubled_hdr_rgb[0])).abs() <= 2,
            "exposure_bias=2.0 must equal 2x HDR (single application, not 4x): biased={biased_rgb:?} vs 2x={doubled_hdr_rgb:?}"
        );
    }
}

