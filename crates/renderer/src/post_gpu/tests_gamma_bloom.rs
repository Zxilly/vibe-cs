use super::{
    DEFAULT_FULL_SCREEN_GAMMA, PostProcessInputs, PostProcessOptions, PostProcessStack,
    tests::{readback_rgba8, sample_exposure, sample_tonemap},
};
use crate::{
    engine::{QualityLevel, RenderQuality},
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

#[test]
fn post_process_gamma_fire_bloom_and_single_exposure_bias_verify_on_vulkan() {
    // P2-7: Confirm RenderQuality::default() matches baseline SPATIAL_FSR1_CONFIG.defaultSharpness (0.2).
    assert!((RenderQuality::default().fsr_sharpness - 0.2).abs() < 1e-6);
    // P2-3: Confirm legacy dead fs_main / compute_ssao were removed from post.wgsl.
    let post_wgsl = include_str!("../shaders/post.wgsl");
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
            fsr_mode: crate::FsrMode::default(),
            upscaler_method: crate::UpscalerMethod::default(),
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
        effects: vibe_cs_source_assets::NativePostEffects::default(),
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
        &PostProcessOptions { full_screen_gamma: 1.2, ..PostProcessOptions::default() },
    );
    let mid_dark = run_center_rgb(
        &mut stack,
        &base_inputs,
        &PostProcessOptions { full_screen_gamma: 3.4, ..PostProcessOptions::default() },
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
            ..PostProcessOptions::default()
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
