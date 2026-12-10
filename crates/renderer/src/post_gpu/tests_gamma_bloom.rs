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

    let base_inputs = PostProcessInputs {
        hdr_view: &hdr_view,
        depth_view: &depth_view,
        depth_multisampled: false,
        render_width: rw,
        render_height: rh,
        output_width: rw,
        output_height: rh,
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

fn map_blur_bloom() -> vibe_cs_source_assets::NativeBloom {
    vibe_cs_source_assets::NativeBloom {
        add_strength: 0.0,
        screen_strength: 0.0,
        blur_strength: 0.6,
        threshold: 1.05,
        threshold_width: 1.661,
        skybox_strength: Some(1.0),
        start_value: None,
        blend_mode: Some(2),
        weights: [0.2; 5],
        tints: [[1.0; 3]; 5],
    }
}

#[test]
fn fire_only_bloom_ignores_map_blur_mode_when_scene_bloom_is_off() {
    use super::bloom::effective_bloom_strengths;
    let map = map_blur_bloom();
    // Scene bloom on: the authored VPOST blend mode drives the composite.
    assert_eq!(effective_bloom_strengths(&map, true, true), (0.0, 0.0, 0.6));
    assert_eq!(effective_bloom_strengths(&map, true, false), (0.0, 0.0, 0.6));
    // Scene bloom off but fire/HE glow present: additive unit strength, no `1 - blur` scene dimming.
    assert_eq!(effective_bloom_strengths(&map, false, true), (1.0, 0.0, 0.0));
    // Nothing to bloom.
    assert_eq!(effective_bloom_strengths(&map, false, false), (0.0, 0.0, 0.0));
}

#[test]
fn karis_resolve_scrubs_fp16_overflow_and_nan_samples() {
    const LUMA: [f32; 3] = [0.2125, 0.7154, 0.0721];
    const HALF_MAX: f32 = 65504.0;
    let resolve = |samples: &[[f32; 3]], scrub: bool| -> [f32; 3] {
        let (mut sum, mut wsum) = ([0.0f32; 3], 0.0f32);
        for s in samples {
            let rgb = s.map(|c| if !scrub { c.max(0.0) } else if c.is_nan() { 0.0 } else { c.clamp(0.0, HALF_MAX) });
            let w = 1.0 / (1.0 + rgb[0] * LUMA[0] + rgb[1] * LUMA[1] + rgb[2] * LUMA[2]);
            for (acc, c) in sum.iter_mut().zip(rgb) {
                *acc += c * w;
            }
            wsum += w;
        }
        sum.map(|c| c / wsum.max(1e-6))
    };
    let samples = [[0.5; 3], [0.5; 3], [0.5; 3], [f32::INFINITY, 2.0, 1.0]];
    // Old contract: `Inf * (1 / (1 + Inf)) = Inf * 0 = NaN` poisons the resolved pixel.
    assert!(resolve(&samples, false)[0].is_nan());
    let fixed = resolve(&samples, true);
    assert!(fixed.iter().all(|c| c.is_finite() && *c >= 0.0), "{fixed:?}");
    // The overflowed highlight is Karis-suppressed (~2.85) instead of dominating the pixel the way an
    // equal-weight box resolve would ((3 * 0.5 + 65504) / 4 ~= 16k).
    assert!(fixed[0] > 0.5 && fixed[0] < 4.0, "{fixed:?}");
    let nan = resolve(&[[0.5; 3], [f32::NAN, 0.5, 0.5]], true);
    assert!(nan.iter().all(|c| c.is_finite()), "{nan:?}");

    let wgsl = include_str!("../shaders/karis_resolve.wgsl");
    assert!(wgsl.contains("const HALF_MAX: f32 = 65504.0;"));
    assert!(wgsl.contains("c.rgb == c.rgb") && wgsl.contains("c.a == c.a"));
    assert!(!wgsl.contains("let rgb = max(c.rgb, vec3<f32>(0.0));"));
}

/// CS2 threshold (downsample_bloomthreshold.frag.slang:51-54, mode 1 at slang:68,80) on the exposed
/// colour with Rec.601 luma, and the composite blur term at unit exposure (frag.slang:157-159).
#[test]
fn cs2_bloom_thresholds_the_exposed_scene_and_blurs_at_unit_exposure() {
    let (threshold, width) = (1.05_f32, 1.661_f32);
    let (x, y) = (-threshold / width, 1.0 / width);
    let weight = |hdr_luma: f32, scalar: f32, bias: f32| {
        let exposed = hdr_luma * scalar * bias;
        (scalar * exposed * y + x).clamp(0.0, 1.0)
    };
    // Exposure enters twice: halving the scalar quarters the ramp input.
    assert!((weight(2.0, 1.0, 1.0) - (2.0 - threshold) / width).abs() < 1e-6);
    // 4 * 0.5 exposed, times the 0.5 scalar again, is 1.0: below the 1.05 threshold.
    assert_eq!(weight(4.0, 0.5, 1.0), 0.0);
    assert_eq!(weight(0.5, 1.0, 1.0), 0.0);
    let bloom = include_str!("../shaders/bloom.wgsl");
    assert!(bloom.contains("dot(exposed, vec3<f32>(0.3, 0.59, 0.11))"));
    assert!(bloom.contains("bloom_threshold_weight(luma * read_tonemap_scalar())"));
    assert!(bloom.contains("return clamp((x - threshold) / width, 0.0, 1.0);"));
    let post = include_str!("../shaders/post.wgsl");
    assert!(post.contains("exposed = exposed + bl * comp.bloom_weights.z;"));
    assert!(post.contains("let bloom_screen_col = bl * frame_exposure;"));
}

fn five_level_bloom(start_value: Option<f32>) -> vibe_cs_source_assets::NativeBloom {
    vibe_cs_source_assets::NativeBloom {
        start_value,
        weights: [0.1, 0.2, 0.3, 0.4, 0.5],
        tints: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.0, 1.0, 1.0]],
        ..map_blur_bloom()
    }
}

/// Every one of the 5 CS2 blur levels (`m_flBlurWeight[i]`, `m_vBlurTint[i]`) gets exactly its own
/// weight * tint once while walking the up-sample chain mip 4 -> 0.
#[test]
fn five_mip_pyramid_applies_each_blur_weight_and_tint_exactly_once() {
    use super::BLOOM_MIP_COUNT;
    use super::bloom::{upsample_tints, weighted_tint};
    assert_eq!(BLOOM_MIP_COUNT, 5);
    let b = five_level_bloom(None);
    // Simulate the chain with one unit "signal" per level; track per-level accumulated tint.
    let mut chain: Vec<[f32; 3]> = Vec::new();
    for level in (0..BLOOM_MIP_COUNT - 1).rev() {
        let (src, cur) = upsample_tints(&b, level);
        if level == BLOOM_MIP_COUNT - 2 {
            chain.push([src[0], src[1], src[2]]);
        } else {
            for c in &mut chain {
                *c = [c[0] * src[0], c[1] * src[1], c[2] * src[2]];
            }
        }
        chain.push([cur[0], cur[1], cur[2]]);
    }
    // chain[0] = mip 4 contribution ... chain[4] = mip 0 contribution.
    for (i, got) in chain.iter().enumerate() {
        let level = BLOOM_MIP_COUNT - 1 - i;
        let want = weighted_tint(&b, level);
        assert_eq!(*got, [want[0], want[1], want[2]], "level {level}");
    }
    let total: [f32; 3] = chain.iter().fold([0.0; 3], |a, c| [a[0] + c[0], a[1] + c[1], a[2] + c[2]]);
    assert!((total[0] - (0.1 + 0.4)).abs() < 1e-6 && (total[1] - (0.2 + 0.4 + 0.5)).abs() < 1e-6);
    assert!((total[2] - (0.3 + 0.5)).abs() < 1e-6, "{total:?}");
}

/// `m_flBloomStartValue`: None/0 is the exact legacy ramp; a start below the threshold opens the knee early.
#[test]
fn bloom_start_value_soft_knee_and_none_preserves_plain_threshold() {
    use super::bloom::bloom_start_value;
    let ramp = |x: f32, t: f32, w: f32, s: f32| -> f32 {
        if s > 0.0 && s < t { ((x - s) / (t + w - s)).clamp(0.0, 1.0) } else { ((x - t) / w).clamp(0.0, 1.0) }
    };
    let (t, w) = (1.05_f32, 1.661_f32);
    assert_eq!(bloom_start_value(&five_level_bloom(None)), 0.0);
    assert_eq!(bloom_start_value(&five_level_bloom(Some(0.0))), 0.0);
    assert_eq!(bloom_start_value(&five_level_bloom(Some(0.8))), 0.8);
    for x in [0.0_f32, 0.5, 1.05, 1.5, 2.0, 2.711, 5.0] {
        assert_eq!(ramp(x, t, w, 0.0), ((x - t) / w).clamp(0.0, 1.0));
    }
    // Knee: below threshold but above start now blooms; saturation point (t + w) is unchanged.
    assert_eq!(ramp(0.9, t, w, 0.0), 0.0);
    assert!(ramp(0.9, t, w, 0.8) > 0.0);
    assert_eq!(ramp(0.8, t, w, 0.8), 0.0);
    assert_eq!(ramp(t + w, t, w, 0.8), 1.0);
    let wgsl = include_str!("../shaders/bloom.wgsl");
    assert!(wgsl.contains("let start = bloom.src_tint.w;"));
    assert!(wgsl.contains("return clamp((x - start) / (threshold + width - start), 0.0, 1.0);"));
}
