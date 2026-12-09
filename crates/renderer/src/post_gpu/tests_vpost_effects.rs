//! VPOST screen effects and tetrahedral color correction on the real composite pass.
use vibe_cs_source_assets::{NativeColorLut, NativePostEffects};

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

fn texture(gpu: &GpuContext, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vpost-test"),
        size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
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
fn vpost_effects_and_tetrahedral_lut_verify_on_vulkan() {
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
    let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("vpost-clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.06, g: 0.06, b: 0.06, a: 1.0 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.5), store: wgpu::StoreOp::Store }),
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
        fade_color: [0.0; 4],
        fade_mode: 0.0,
        color_correction_default_weight: 1.0,
        effects: NativePostEffects::default(),
    };
    let render = |stack: &mut PostProcessStack, inputs: &PostProcessInputs<'_>| {
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        stack.execute_with_options(&mut enc, &gpu.queue, inputs, &PostProcessOptions::default(), &out_view);
        gpu.queue.submit(Some(enc.finish()));
        readback_rgba8(&gpu, &out, SIZE, SIZE)
    };
    let (mid, corner) = (SIZE / 2, 0);

    // Inactive effects leave a flat field flat.
    let plain = render(&mut stack, &base);
    let grey = pixel(&plain, mid, mid);
    assert_eq!(pixel(&plain, corner, corner), grey);
    assert!((40..=215).contains(&grey[0]), "mid-tone input expected, got {grey:?}");

    // Vignette darkens the corners and leaves the centre.
    let vignette = NativePostEffects {
        vignette_start: 0.25,
        vignette_end: 1.0,
        vignette_strength: 0.8,
        ..NativePostEffects::default()
    };
    let vignetted = render(&mut stack, &PostProcessInputs { effects: vignette, ..base });
    assert!(pixel(&vignetted, mid, mid)[0].abs_diff(grey[0]) <= 1);
    assert!(pixel(&vignetted, corner, corner)[0] + 60 < grey[0]);

    // Local contrast and chromatic aberration are edge effects: a flat field is unchanged.
    let edges = NativePostEffects { local_contrast: 1.0, chromatic_aberration: 1.0, ..NativePostEffects::default() };
    let flat = render(&mut stack, &PostProcessInputs { effects: edges, ..base });
    for (x, y) in [(mid, mid), (corner, corner), (SIZE - 1, mid)] {
        let got = pixel(&flat, x, y);
        assert!(got.iter().zip(grey).all(|(a, b)| a.abs_diff(b) <= 1), "({x},{y}) {got:?} vs {grey:?}");
    }

    // Grain perturbs the image pixel to pixel.
    let grain = NativePostEffects { grain_strength: 0.2, ..NativePostEffects::default() };
    let grained = render(&mut stack, &PostProcessInputs { effects: grain, ..base });
    let distinct: std::collections::BTreeSet<u8> = (0..SIZE).map(|x| pixel(&grained, x, mid)[0]).collect();
    assert!(distinct.len() > 8, "grain must vary across a row: {distinct:?}");

    // A 2^3 LUT whose only white corner is (1,1,1): tetrahedral interpolation maps the
    // neutral axis to itself, trilinear would cube it.
    let mut data = vec![0_u8; 2 * 2 * 2 * 4];
    for texel in data.chunks_mut(4) {
        texel[3] = 255;
    }
    data[7 * 4..7 * 4 + 3].copy_from_slice(&[255, 255, 255]);
    stack.upload_lut(&gpu, Some(&NativeColorLut { size: 2, data }));
    let bypass = render(&mut stack, &base);
    let graded = render(&mut stack, &PostProcessInputs { color_correction_default_weight: 0.0, ..base });
    let before = pixel(&bypass, mid, mid);
    let after = pixel(&graded, mid, mid);
    let trilinear = (f32::from(before[0]) / 255.0).powi(3) * 255.0;
    assert!(after[0].abs_diff(before[0]) <= 2, "tetrahedral neutral axis: {after:?} vs {before:?}");
    assert!((f32::from(after[0]) - trilinear).abs() > 20.0, "must not be trilinear ({trilinear})");
    assert!(after[0].abs_diff(after[1]) <= 1 && after[1].abs_diff(after[2]) <= 1);

    // The source stays below any bloom threshold. Contrast should reach deep into both
    // sides of the edge, beyond the old sharpening filter's two-texel footprint.
    let mut step = Vec::new();
    for _y in 0..SIZE {
        for x in 0..SIZE {
            let luma = if x < mid { 0.035 } else { 0.12 };
            for value in [luma, luma, luma, 1.0] {
                step.extend_from_slice(&crate::smoke_gpu::f32_to_f16(value).to_le_bytes());
            }
        }
    }
    gpu.queue.write_texture(
        hdr.as_image_copy(),
        &step,
        wgpu::TexelCopyBufferLayout {
            bytes_per_row: Some(SIZE * 8),
            rows_per_image: Some(SIZE),
            ..Default::default()
        },
        hdr.size(),
    );
    let plain_step = render(&mut stack, &base);
    let contrast_step = render(&mut stack, &PostProcessInputs {
        effects: NativePostEffects { local_contrast: 1.0, ..NativePostEffects::default() },
        ..base
    });
    for offset in [8, 18] {
        let dark_x = mid - offset;
        let light_x = mid + offset;
        assert!(pixel(&contrast_step, dark_x, mid)[0] < pixel(&plain_step, dark_x, mid)[0]);
        assert!(pixel(&contrast_step, light_x, mid)[0] > pixel(&plain_step, light_x, mid)[0]);
    }

}
