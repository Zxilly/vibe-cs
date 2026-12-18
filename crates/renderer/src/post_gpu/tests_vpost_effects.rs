//! VPOST filmic curve and trilinear LUT on the real composite pass.
use vibe_cs_source_assets::NativeColorLut;

use super::{
    PostProcessInputs, PostProcessOptions, PostProcessStack,
    tests::{readback_rgba8, sample_exposure, sample_tonemap},
};
use crate::{
    engine::{QualityLevel, RenderQuality},
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

const SIZE: u32 = 64;

fn texture(
    gpu: &GpuContext,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vpost-test"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn pixel(image: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * SIZE + x) * 4) as usize;
    [image[i], image[i + 1], image[i + 2]]
}

#[test]
fn vpost_filmic_curve_and_trilinear_lut_verify_on_vulkan() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let mut stack = PostProcessStack::new(&gpu);
    let target = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
    let hdr = texture(&gpu, HDR_FORMAT, target | wgpu::TextureUsages::COPY_DST);
    let depth = texture(&gpu, DEPTH_FORMAT, target);
    let out = texture(
        &gpu,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let out_view = out.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("vpost-clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.06,
                        g: 0.06,
                        b: 0.06,
                        a: 1.0,
                    }),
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
            ..Default::default()
        });
    }
    gpu.queue.submit(Some(enc.finish()));

    let base = PostProcessInputs {
        hdr_view: &hdr_view,
        depth_view: &depth_view,
        depth_multisampled: false,
        render_width: SIZE,
        render_height: SIZE,
        output_width: SIZE,
        output_height: SIZE,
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
        exposure_pre_roll: 0,
        fade_color: [0.0; 4],
        fade_mode: 0.0,
        color_correction_default_weight: 1.0,
    };
    let render = |stack: &mut PostProcessStack, inputs: &PostProcessInputs<'_>| {
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        stack.execute_with_options(
            &mut enc,
            &gpu.queue,
            inputs,
            &PostProcessOptions::default(),
            &out_view,
        );
        gpu.queue.submit(Some(enc.finish()));
        readback_rgba8(&gpu, &out, SIZE, SIZE)
    };
    let mid = SIZE / 2;

    let plain = render(&mut stack, &base);
    let grey = pixel(&plain, mid, mid);
    assert_eq!(pixel(&plain, 0, 0), grey);
    assert!(
        (40..=215).contains(&grey[0]),
        "mid-tone input expected, got {grey:?}"
    );

    // Static 0, dynamic 0. Use the resolved half-float input when comparing output codes.
    let tone = base.tonemap;
    let sample = crate::smoke_gpu::f16_to_f32(crate::smoke_gpu::f32_to_f16(0.06));
    let x = (sample * 2.8).min(tone.white);
    let m = tone.shoulder * x;
    let linear = ((x * (m + tone.linear_angle * tone.linear_strength)
        + tone.toe_strength * tone.toe_num)
        / (x * (m + tone.linear_strength) + tone.toe_strength * tone.toe_den)
        - tone.toe_num / tone.toe_den)
        * tone.gain;
    let expected = (linear.powf(0.416_666_66) * 1.055 - 0.055) * 255.0;
    assert!(
        (f32::from(grey[0]) - expected).abs() <= 1.0,
        "{grey:?} vs {expected}"
    );

    if gpu
        .device
        .features()
        .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
    {
        // Constant channels make both random offsets immaterial. The two extremes
        // must straddle green, even with exposure applied before compression.
        let noise = vibe_cs_source_assets::NativeMip {
            width: 256,
            height: 256,
            data: [0, 128, 255, 0].repeat(256 * 256),
        };
        let noise_view = crate::gpu::upload_blue_noise(&gpu, Some(&noise));
        stack.set_resolve_noise(&gpu, Some(&noise_view));
        let mut biased = PostProcessInputs { ..base };
        biased.quality.exposure_bias = 2.0;
        let rgb = pixel(&render(&mut stack, &biased), mid, mid);
        assert!(rgb[0] < rgb[1] && rgb[1] < rgb[2], "{rgb:?}");
        let msaa = PostProcessInputs {
            depth_multisampled: true,
            ..biased
        };
        let reference = pixel(&render(&mut stack, &msaa), mid, mid);
        assert_eq!(reference, [reference[0]; 3]);
        assert!(
            reference[1].abs_diff(rgb[1]) <= 1,
            "{reference:?} vs {rgb:?}"
        );
        biased.quality.fsr_sharpness = 0.2;
        let sharpened = pixel(&render(&mut stack, &biased), mid, mid);
        assert!(
            sharpened[1].abs_diff(rgb[1]) <= 1,
            "{sharpened:?} vs {rgb:?}"
        );

        // Change the exposure ceiling on successive zero-preroll resets to exercise both history
        // bindings and verify cold resets snap directly to the clamped metered target.
        let mut auto = PostProcessInputs {
            exposure: sample_exposure(true),
            ..base
        };
        for maximum in [3.75, 0.75] {
            auto.exposure.max = maximum;
            let adapted = pixel(&render(&mut stack, &auto), mid, mid);
            let mut fixed = PostProcessInputs { ..base };
            fixed.quality.exposure_bias = stack.read_adapted_exposure(&gpu);
            assert_eq!(adapted, pixel(&render(&mut stack, &fixed), mid, mid));
        }
        stack.set_resolve_noise(&gpu, None);
        assert_eq!(render(&mut stack, &base), plain);
    }

    // Only the (1,1,1) corner is white, so filtering cubes a neutral input.
    let mut data = vec![0_u8; 2 * 2 * 2 * 4];
    for texel in data.chunks_mut(4) {
        texel[3] = 255;
    }
    data[7 * 4..7 * 4 + 3].copy_from_slice(&[255, 255, 255]);
    stack.upload_lut(&gpu, Some(&NativeColorLut { size: 2, data }));
    let bypass = render(&mut stack, &base);
    let graded = render(
        &mut stack,
        &PostProcessInputs {
            color_correction_default_weight: 0.0,
            ..base
        },
    );
    let before = pixel(&bypass, mid, mid);
    let after = pixel(&graded, mid, mid);
    let trilinear = (f32::from(before[0]) / 255.0).powi(3) * 255.0;
    assert!(
        (f32::from(after[0]) - trilinear).abs() <= 2.0,
        "{after:?} vs {trilinear}"
    );
    assert!(after[0].abs_diff(after[1]) <= 1 && after[1].abs_diff(after[2]) <= 1);
}

#[test]
fn filmic_curve_uses_the_shader_operation_order() {
    let wgsl = include_str!("../shaders/post.wgsl");
    assert!(wgsl.contains("min(hdr * 2.8, vec3<f32>(post.tone_range.z))"));
    assert!(wgsl.contains("post.tone_curve.z * post.tone_curve.y"));
    assert!(wgsl.contains("num / den - vec3<f32>(post.tone_range.x / post.tone_range.y)"));
}

/// The 32-wide Valve combo uses 0.96875 and 0.015625. The renderer
/// derives the equivalent texel-centre mapping for the uploaded texture.
#[test]
fn lut_color_range_maps_to_identity_lattice() {
    for size in [2_u16, 16, 32, 33] {
        let n = f32::from(size);
        let (scale, offset) = ((n - 1.0) / n, 0.5 / n);
        for step in 0..=20_u8 {
            let c = f32::from(step) / 20.0;
            let lattice = (c * scale + offset) * n - 0.5;
            assert!(
                (lattice - c * (n - 1.0)).abs() < 1e-4,
                "N {size}, c {c}: {lattice}"
            );
            let identity = lattice / (n - 1.0);
            assert!(
                (identity - c).abs() < 1e-5,
                "identity LUT must return {c}, got {identity}"
            );
        }
    }
    let wgsl = include_str!("../shaders/post.wgsl");
    assert!(
        wgsl.contains("* comp.lut_info.x + vec3<f32>(comp.lut_info.y)"),
        "lut range uniforms must be live"
    );
}
