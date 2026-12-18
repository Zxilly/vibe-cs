use super::{
    Dof2Frame, OutlineGlowsFrame, PostProcessInputs, PostProcessStack,
    tests::{readback_rgba8, sample_exposure, sample_tonemap},
};
use crate::{
    engine::RenderQuality,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    smoke_gpu::f32_to_f16,
};
use wgpu::{TextureFormat, TextureUsages as Usage};

const SIZE: u32 = 64;

fn texture(
    gpu: &GpuContext,
    size: u32,
    format: TextureFormat,
    samples: u32,
    bytes: &[u8],
) -> wgpu::TextureView {
    let mut usage = Usage::TEXTURE_BINDING;
    if bytes.is_empty() {
        usage |= Usage::RENDER_ATTACHMENT;
        if samples == 1 {
            usage |= Usage::COPY_SRC;
        }
    } else {
        usage |= Usage::COPY_DST;
    }
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("post-order-fixture"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    if !bytes.is_empty() {
        gpu.queue.write_texture(
            tex.as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes.len() as u32 / size),
                rows_per_image: None,
            },
            tex.size(),
        );
    }
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn scene(gpu: &GpuContext, bright: f32) -> wgpu::TextureView {
    let pixels: Vec<_> = (0..SIZE * SIZE)
        .flat_map(|i| {
            let r = if i % SIZE < SIZE / 2 { 0.0 } else { bright };
            [r, 0.0, 0.0, 1.0].map(f32_to_f16)
        })
        .collect();
    texture(gpu, SIZE, HDR_FORMAT, 1, bytemuck::cast_slice(&pixels))
}

fn depth(gpu: &GpuContext, samples: u32, z: f32) -> wgpu::TextureView {
    let view = texture(gpu, SIZE, DEPTH_FORMAT, samples, &[]);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(z),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    }));
    gpu.queue.submit([enc.finish()]);
    view
}

fn render(
    gpu: &GpuContext,
    stack: &mut PostProcessStack,
    hdr: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    output_size: u32,
    sharpness: f32,
    cmaa2: bool,
) -> Vec<u8> {
    let output = texture(gpu, output_size, TextureFormat::Rgba8Unorm, 1, &[]);
    let inputs = PostProcessInputs {
        hdr_view: hdr,
        depth_view: depth,
        depth_multisampled: depth.texture().sample_count() > 1,
        render_width: SIZE,
        render_height: SIZE,
        output_width: output_size,
        output_height: output_size,
        tonemap: sample_tonemap(),
        exposure: sample_exposure(false),
        bloom: None,
        quality: RenderQuality {
            bloom_enabled: false,
            fsr_sharpness: sharpness,
            exposure_bias: 1.0,
            cmaa2_enabled: cmaa2,
            msaa_samples: depth.texture().sample_count(),
            ..RenderQuality::default()
        },
        aperture: [0.0, 0.0, 1.0, 1.0],
        letterbox_enabled: false,
        dt_seconds: 0.0,
        reset_history: true,
        exposure_pre_roll: 0,
        fade_color: [0.0; 4],
        fade_mode: 0.0,
        color_correction_default_weight: 0.0,
    };
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    stack.execute(&mut enc, &gpu.queue, &inputs, &output);
    gpu.queue.submit([enc.finish()]);
    readback_rgba8(gpu, output.texture(), output_size, output_size)
}

fn red(pixels: &[u8], x: u32, y: u32) -> u8 {
    pixels[((y * SIZE + x) * 4) as usize]
}

#[test]
fn dof2_focus_rejects_taps_and_near_and_far_gather_hdr() {
    let gpu = GpuContext::new(None).expect("gpu");
    let mut stack = PostProcessStack::new(&gpu);
    // Keep both the bright side and the one-tap mean below display saturation.
    let bright = 0.25;
    let source = scene(&gpu, bright);
    let mean = scene(&gpu, bright / 2.0);
    let mid = SIZE / 2;
    let lens = Dof2Frame {
        inverse_view_projection: glam::Mat4::IDENTITY,
        lens_plane: [0.0, 0.0, 1.0, 0.0],
        distances: [0.0, 0.25, 0.75, 1.0],
        uv_scale: [1.0; 2],
        depth_range: [0.0, 1.0],
        radius: 1.0,
        taps: [[1.0 / SIZE as f32, 0.0, 0.0, 1.0]].into(),
    };
    for (samples, z) in [(1, 0.5), (1, 0.0), (4, 1.0)] {
        let d = depth(&gpu, samples, z);
        let reference = render(&gpu, &mut stack, &mean, &d, SIZE, 0.0, false);
        stack.set_dof2_frame(lens.clone());
        let result = render(&gpu, &mut stack, &source, &d, SIZE, 0.0, false);
        let expected = if z == 0.5 {
            0
        } else {
            red(&reference, mid, mid)
        };
        assert_eq!(red(&result, mid - 1, mid), expected);
        assert!(red(&result, mid, mid) > expected);
        let reset = render(&gpu, &mut stack, &source, &d, SIZE, 0.0, false);
        assert_eq!(red(&reset, mid - 1, mid), 0);
        assert_eq!(red(&result, mid, mid), red(&reset, mid, mid));
    }
}

#[test]
fn outline_reduction_matches_quarter_solid_and_excludes_stencil() {
    let gpu = GpuContext::new(None).expect("gpu");
    let mut stack = PostProcessStack::new(&gpu);
    let source = scene(&gpu, 0.0);
    let d = depth(&gpu, 1, 1.0);
    let inside = |i: u32, size: u32| {
        let range = size * 3 / 8..size * 5 / 8;
        range.contains(&(i % size)) && range.contains(&(i / size))
    };
    let covered: Vec<_> = (0..SIZE * SIZE)
        .map(|i| u8::from(inside(i, SIZE)))
        .collect();
    let stencil = texture(&gpu, SIZE, TextureFormat::R8Uint, 1, &covered);
    let mut first = None;
    for size in [SIZE, SIZE / 2, SIZE / 4] {
        let mask: Vec<_> = (0..size * size)
            .flat_map(|i| {
                if inside(i, size) {
                    [255, 0, 0, 0]
                } else {
                    [0, 0, 0, 255]
                }
            })
            .collect();
        stack.set_outline_glows_frame(OutlineGlowsFrame {
            solid: texture(&gpu, size, TextureFormat::Rgba8UnormSrgb, 1, &mask),
            stencil: stencil.clone(),
            width: 1.0,
        });
        let result = render(&gpu, &mut stack, &source, &d, SIZE, 0.0, false);
        assert_eq!(red(&result, 32, 32), 0);
        assert_eq!(red(&result, 0, 0), 0);
        assert!(red(&result, 23, 32) > red(&result, 19, 32));
        assert!(red(&result, 32, 23) > red(&result, 32, 19));
        assert!(
            result
                .iter()
                .eq(first.get_or_insert_with(|| result.clone()).iter())
        );
    }
    let reset = render(&gpu, &mut stack, &source, &d, SIZE, 0.0, false);
    assert_eq!(red(&reset, 23, 32), 0);
}

#[test]
fn spatial_filters_see_the_same_graded_edge_above_tonemap_white() {
    let gpu = GpuContext::new(None).expect("gpu");
    let mut stack = PostProcessStack::new(&gpu);
    let d = depth(&gpu, 1, 1.0);
    let white = sample_tonemap().white / 2.8;
    let a = scene(&gpu, white);
    let b = scene(&gpu, white * 16.0);
    let data = [32, 32, 32, 255, 192, 192, 192, 255].repeat(4);
    stack.upload_lut(
        &gpu,
        Some(&vibe_cs_source_assets::NativeColorLut { size: 2, data }),
    );
    for (size, sharp, aa) in [(128, 0.0, false), (128, 1.0, true), (64, 1.0, false)] {
        let left = render(&gpu, &mut stack, &a, &d, size, sharp, aa);
        let right = render(&gpu, &mut stack, &b, &d, size, sharp, aa);
        assert!(
            left == right,
            "filter sampled unclipped HDR: size={size} sharp={sharp}"
        );
        let row = &left[(size * size * 2) as usize..];
        assert!(row[32] < row[(size as usize - 8) * 4]);
        let targets = stack.targets.as_ref().unwrap();
        let graded = targets.spatial_source.as_ref().unwrap();
        assert_eq!((graded.width, graded.height), (SIZE, SIZE));
        assert_eq!(graded.tex.format(), TextureFormat::Rgba8Unorm);
        if size != SIZE {
            assert_eq!(targets.fsr1_easu_bg_cache.as_ref().unwrap().0, graded.view);
        }
        if sharp > 0.0 {
            let src = targets.fsr_easu.as_ref().unwrap_or(graded);
            assert_eq!(targets.fsr1_rcas_bg_cache.as_ref().unwrap().0, src.view);
        }
    }
}
