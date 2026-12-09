use std::sync::Arc;

use bytemuck::Zeroable;
use wgpu::util::DeviceExt;

use crate::{
    gpu::GpuContext,
    pipelines::{HDR_FORMAT, PostUniforms},
};

use super::{
    BloomUniforms, CompositeUniforms, DEFAULT_FULL_SCREEN_GAMMA, ExposureUniforms, Fsr1Uniforms,
    PostProcessStack, SaoUniforms,
    lut::create_identity_lut,
    pass_helpers::{
        PostBindGroupLayouts, create_fs_pipeline, create_post_bind_group_layouts,
        prepend_depth_helpers,
    },
    targets::{
        TexturePair, create_init_depth_one, create_init_r8_zero, create_init_r32f,
        create_init_rg32f,
    },
};

impl PostProcessStack {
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
        let fallback_smoke_zero = create_init_r8_zero(device, queue, "post-fallback-smoke-zero");
        let fallback_vm_depth_one = create_init_depth_one(device, queue, "post-fallback-vm-depth-one");
        let expo_history = [
            create_init_r32f(device, queue, "post-expo-hist-0", 1.0),
            create_init_r32f(device, queue, "post-expo-hist-1", 1.0),
        ];
        let lut = create_identity_lut(device, queue);

        // Compile all WGSL shader modules (single-sample & MSAA depth variants where needed).
        let sao_body = include_str!("../shaders/sao.wgsl");
        let sao_single_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sao-single-shader"),
            source: wgpu::ShaderSource::Wgsl(prepend_depth_helpers(1, false, sao_body).into()),
        });
        let sao_msaa_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sao-msaa-shader"),
            source: wgpu::ShaderSource::Wgsl(prepend_depth_helpers(1, true, sao_body).into()),
        });

        let bloom_body = include_str!("../shaders/bloom.wgsl");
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
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/exposure.wgsl").into()),
        });
        let fsr1_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fsr1-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/fsr1.wgsl").into()),
        });

        let post_body = include_str!("../shaders/post.wgsl");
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


        let PostBindGroupLayouts {
            sao_est_single_bgl,
            sao_est_msaa_bgl,
            sao_blur_bgl,
            bloom_single_bgl,
            bloom_msaa_bgl,
            bloom_filter_bgl,
            fire_bloom_bgl,
            expo_hist_bgl,
            expo_adapt_bgl,
            fsr1_bgl,
            comp_g0_single_bgl,
            comp_g0_msaa_bgl,
            comp_g1_bgl,
        } = create_post_bind_group_layouts(device);

        // Pipelines
        let sao_est_single_pipe = create_fs_pipeline(
            device,
            cache,
            "sao-est-single-pipe",
            &[Some(&sao_est_single_bgl)],
            &sao_single_mod,
            "fs_estimate",
            wgpu::TextureFormat::Rg16Float,
        );
        let sao_est_msaa_pipe = create_fs_pipeline(
            device,
            cache,
            "sao-est-msaa-pipe",
            &[Some(&sao_est_msaa_bgl)],
            &sao_msaa_mod,
            "fs_estimate",
            wgpu::TextureFormat::Rg16Float,
        );
        let sao_blur_pipe = create_fs_pipeline(
            device,
            cache,
            "sao-blur-pipe",
            &[Some(&sao_blur_bgl)],
            &sao_single_mod,
            "fs_blur",
            wgpu::TextureFormat::Rg16Float,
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

        let expo_hist_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("expo-hist-pl"),
            bind_group_layouts: &[Some(&expo_hist_bgl)],
            immediate_size: 0,
        });
        let expo_hist_pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("expo-hist-pipe"),
            layout: Some(&expo_hist_layout),
            module: &expo_mod,
            entry_point: Some("cs_histogram"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache,
        });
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
        let expo_hist_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("expo-hist-bins"),
            size: 256 * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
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
            fallback_smoke_zero,
            fallback_vm_depth_one,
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
            expo_hist_bgl,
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
            expo_hist_pipe,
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
            expo_hist_buf,
            fsr1_buf,
            fsr3: None,
            fsr3_frame: None,
            fsr3_force_reset: true,
            post_g0_buf,
            comp_g1_buf,
            grain_time: 0.0,
            cmaa2: super::cmaa2::Cmaa2Pass::new(device, output_format),
            targets: None,
        }
    }
}
