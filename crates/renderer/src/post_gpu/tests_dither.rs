//! Valve-style screen-space triangular dither in the final composite: mean-preserving within
//! 1/255 on a neutral gradient while breaking flat 8-bit quantization bands.
use vibe_cs_source_assets::NativePostEffects;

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
        label: Some("dither-test"),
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

/// Per-column mean of the red channel and per-column distinct-code count.
fn column_stats(image: &[u8]) -> Vec<(f64, usize)> {
    (0..SIZE)
        .map(|x| {
            let codes: Vec<u8> = (0..SIZE).map(|y| image[((y * SIZE + x) * 4) as usize]).collect();
            let mean = codes.iter().map(|&c| f64::from(c)).sum::<f64>() / f64::from(SIZE);
            let distinct: std::collections::BTreeSet<u8> = codes.into_iter().collect();
            (mean, distinct.len())
        })
        .collect()
}

#[test]
fn screen_space_dither_is_mean_preserving_and_breaks_bands() {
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
    // Subtle neutral horizontal ramp (a few output codes wide): constant down each column.
    let mut ramp = Vec::new();
    for _y in 0..SIZE {
        for x in 0..SIZE {
            let t = u16::try_from(x).map_or(0.0, f32::from) / 63.0;
            let luma = 0.06 * (1.0 + 0.06 * t);
            for value in [luma, luma, luma, 1.0] {
                ramp.extend_from_slice(&crate::smoke_gpu::f32_to_f16(value).to_le_bytes());
            }
        }
    }
    gpu.queue.write_texture(
        hdr.as_image_copy(),
        &ramp,
        wgpu::TexelCopyBufferLayout { bytes_per_row: Some(SIZE * 8), rows_per_image: Some(SIZE), ..Default::default() },
        hdr.size(),
    );
    let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let out_view = out.create_view(&wgpu::TextureViewDescriptor::default());
    let inputs = PostProcessInputs {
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
    let render = |stack: &mut PostProcessStack, dither: bool| {
        stack.set_dither_enabled(dither);
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        stack.execute_with_options(&mut enc, &gpu.queue, &inputs, &PostProcessOptions::default(), &out_view);
        gpu.queue.submit(Some(enc.finish()));
        readback_rgba8(&gpu, &out, SIZE, SIZE)
    };
    let plain = render(&mut stack, false);
    let dithered = render(&mut stack, true);
    let plain_cols = column_stats(&plain);
    let dith_cols = column_stats(&dithered);

    // Undithered: every column is one flat code and the ramp quantizes into a staircase.
    assert!(plain_cols.iter().all(|&(_, n)| n == 1), "undithered columns must be flat");
    let first = plain_cols[0].0;
    let last = plain_cols[SIZE as usize - 1].0;
    assert!(last - first >= 2.0 && last - first <= 12.0, "ramp must span a few codes: {first}..{last}");

    // Neutral: dither is identical on R/G/B, and never moves a pixel more than one code.
    for (i, (d, p)) in dithered.chunks(4).zip(plain.chunks(4)).enumerate() {
        assert!(d[0] == d[1] && d[1] == d[2], "pixel {i} must stay neutral: {d:?}");
        assert!(d[0].abs_diff(p[0]) <= 1, "pixel {i}: {d:?} vs {p:?}");
    }
    // Mean-preserving within 1/255 per column and much tighter over the whole image.
    let mean = |cols: &[(f64, usize)]| cols.iter().map(|c| c.0).sum::<f64>() / f64::from(SIZE);
    let global = (mean(&dith_cols) - mean(&plain_cols)).abs();
    assert!(global <= 0.25, "global mean shift {global} codes");
    for (x, (d, p)) in dith_cols.iter().zip(&plain_cols).enumerate() {
        assert!((d.0 - p.0).abs() <= 1.0, "column {x}: {} vs {}", d.0, p.0);
    }

    // Bands broken: many columns now mix two codes, and inside one interior undithered band the
    // dithered column means rise from the band's start to its end (tracking the true gradient).
    let mixed = dith_cols.iter().filter(|c| c.1 >= 2).count();
    assert!(mixed >= SIZE as usize / 4, "dither must split flat columns, only {mixed} mixed");
    let mut best: Option<(usize, usize)> = None;
    let mut start = 0;
    for x in 1..=SIZE as usize {
        if x == SIZE as usize || plain_cols[x].0 != plain_cols[start].0 {
            let interior = start > 0 && x < SIZE as usize;
            if interior && best.is_none_or(|(s, e)| x - start > e - s) {
                best = Some((start, x));
            }
            start = x;
        }
    }
    let (s, e) = best.expect("an interior quantization band");
    assert!(e - s >= 6, "band too narrow: {s}..{e}");
    let quarter = ((e - s) / 4).max(1);
    let span = f64::from(u32::try_from(quarter).unwrap_or(1));
    let head = dith_cols[s..s + quarter].iter().map(|c| c.0).sum::<f64>() / span;
    let tail = dith_cols[e - quarter..e].iter().map(|c| c.0).sum::<f64>() / span;
    assert!(tail > head + 0.2, "dithered band {s}..{e} must ramp: head {head}, tail {tail}");
}
