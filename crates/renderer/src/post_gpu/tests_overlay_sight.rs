use wgpu::util::{DeviceExt, TextureBlitter, TextureDataOrder};

use super::{IronSightBlurPass, OverlaySmokePass, ScreenParticlesCombinePass};
use crate::{
    gpu::GpuContext,
    pipelines::HDR_FORMAT,
    smoke_gpu::{f16_to_f32, f32_to_f16},
};

fn upload(
    gpu: &GpuContext,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    bytes: &[u8],
) -> wgpu::TextureView {
    gpu.device
        .create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("overlay-fixture"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            TextureDataOrder::LayerMajor,
            bytes,
        )
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn hdr(gpu: &GpuContext, w: u32, h: u32, pixels: &[[f32; 4]]) -> wgpu::TextureView {
    let data = pixels.iter().map(|p| p.map(f32_to_f16)).collect::<Vec<_>>();
    upload(gpu, w, h, HDR_FORMAT, bytemuck::cast_slice(&data))
}

fn read(gpu: &GpuContext, view: &wgpu::TextureView) -> Vec<[f32; 4]> {
    let tex = view.texture();
    let stride = (tex.width() * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("overlay-readback"),
        size: u64::from(stride * tex.height()),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        tex.size(),
    );
    gpu.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let data = buf.slice(..).get_mapped_range().unwrap();
    data.chunks_exact(stride as usize)
        .flat_map(|row| {
            bytemuck::cast_slice::<u8, [u16; 4]>(&row[..tex.width() as usize * 8])
                .iter()
                .map(|p| p.map(f16_to_f32))
        })
        .collect()
}

fn near(got: [f32; 4], expected: [f32; 4], tolerance: f32) {
    assert!(
        got.iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() <= tolerance),
        "{got:?} != {expected:?}"
    );
}

#[test]
fn smoke_corners_world_and_viewmodel_share_one_tick() {
    let gpu = GpuContext::new(None).unwrap();
    let mut pass = OverlaySmokePass::new(&gpu);
    let depth = hdr(&gpu, 4, 4, &[[100., 20., 4., 1.]; 16]);
    let colors: [_; 16] =
        std::array::from_fn(|i| [f32::from(i % 4 >= 2), f32::from(i >= 8), 0., 1.]);
    let color = hdr(&gpu, 4, 4, &colors);
    let world = hdr(&gpu, 2, 2, &[[0., 0., 2., 1.]; 4]);
    let vm = hdr(&gpu, 2, 2, &[[0., 0., 2., 1.]; 4]);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(pass.update(&gpu, &mut enc, &depth, &color, 0.51, false));
    pass.draw_world(&gpu, &mut enc, &world, 1.0);
    pass.draw_viewmodel(&gpu, &mut enc, &vm, 1.0);
    gpu.queue.submit([enc.finish()]);
    let a = read(&gpu, &world);
    let b = read(&gpu, &vm);
    for (i, (x, y)) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)]
        .into_iter()
        .enumerate()
    {
        near(a[i], [x, y, 0., 1.], 0.001);
        near(b[i], [x * 0.75, y * 0.75, 0.5, 0.8125], 0.001);
    }
}

#[test]
fn smoke_overlay_tests_opaque_view_depth_instead_of_first_wisp() {
    let gpu = GpuContext::new(None).unwrap();
    let mut pass = OverlaySmokePass::new(&gpu);
    let depth = hdr(
        &gpu,
        4,
        4,
        &std::array::from_fn::<_, 16, _>(|i| {
            // All rays enter the same wisp. Only the upper left reaches
            // opacity within the cutoff, even at the wide-FOV corner.
            let depth = if i % 4 < 2 { 26.0 } else { 80.0 };
            [200., depth, 4., f32::from(i < 8)]
        }),
    );
    let color = hdr(&gpu, 4, 4, &[[1., 0., 0., 1.]; 16]);
    let world = hdr(&gpu, 2, 2, &[[0.; 4]; 4]);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    pass.update(&gpu, &mut enc, &depth, &color, 0.51, false);
    assert!(!pass.update(&gpu, &mut enc, &depth, &color, 0., false));
    pass.draw_world(&gpu, &mut enc, &world, 1.);
    gpu.queue.submit([enc.finish()]);
    let pixels = read(&gpu, &world);
    assert!(pixels[0][0] > 0.3);
    assert!(pixels[1][0] < 0.03 && pixels[2][0] < 0.03);
    assert!(pixels[3][0] < 0.001);
}

#[test]
fn smoke_history_keeps_dim_light_from_a_single_short_tick() {
    let gpu = GpuContext::new(None).unwrap();
    let mut pass = OverlaySmokePass::new(&gpu);
    let depth = hdr(&gpu, 1, 1, &[[100., 20., 4., 1.]]);
    let color = hdr(&gpu, 1, 1, &[[0.04, 0., 0., 1.]]);
    let world = hdr(&gpu, 1, 1, &[[0.; 4]]);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(pass.update(&gpu, &mut enc, &depth, &color, 0.02, false));
    pass.draw_world(&gpu, &mut enc, &world, 1.);
    gpu.queue.submit([enc.finish()]);
    // One 4/255 tick integrates 0.04 * 8/255, below half an 8-bit
    // linear step but four sRGB steps. Coverage remains linear UNORM.
    let t: f32 = (24. / 255.) / 0.95;
    let alpha = t * t * (3. - 2. * t);
    let red = 4. / (255. * 12.92) * alpha;
    let pixel = read(&gpu, &world)[0];
    assert!((pixel[0] - red).abs() < 2e-6, "{pixel:?}");
    assert!((pixel[3] - alpha * alpha).abs() < 1e-5, "{pixel:?}");
}

#[test]
fn smoke_swaps_only_on_whole_ticks_and_decays_outside() {
    let gpu = GpuContext::new(None).unwrap();
    let mut pass = OverlaySmokePass::new(&gpu);
    let inside = hdr(&gpu, 1, 1, &[[100., 20., 4., 0.8]]);
    let outside = hdr(&gpu, 1, 1, &[[100., 60., 40., 0.8]]);
    let red = 1.;
    let color = hdr(&gpu, 1, 1, &[[red, 0., 0., 0.8]]);
    let scene = || hdr(&gpu, 1, 1, &[[0.; 4]]);
    let [first, second, cleared, ramp] = std::array::from_fn(|_| scene());
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    pass.update(&gpu, &mut enc, &inside, &color, 0.51, false);
    assert!(!pass.update(&gpu, &mut enc, &outside, &color, 0.01, true));
    pass.draw_world(&gpu, &mut enc, &first, 1.0);
    assert!(pass.update(&gpu, &mut enc, &outside, &color, 0.01, false));
    pass.draw_world(&gpu, &mut enc, &second, 1.0);
    pass.reset_history();
    pass.update(&gpu, &mut enc, &outside, &color, 0.02, false);
    pass.draw_world(&gpu, &mut enc, &cleared, 1.0);
    pass.update(&gpu, &mut enc, &inside, &color, 0.04, false);
    pass.draw_world(&gpu, &mut enc, &ramp, 1.0);
    gpu.queue.submit([enc.finish()]);
    let expected = |red: f32, alpha: f32| {
        let t = alpha / 0.95;
        let s = t * t * (3.0 - 2.0 * t);
        // Compare in the same RGBA16F representation as the HDR readback.
        [red * s, 0., 0., s * s].map(|v| f16_to_f32(f32_to_f16(v)))
    };
    near(read(&gpu, &first)[0], expected(red, 0.8), 0.001);
    // One 4/255 tick: (204 - 1.9 * 4) / 2 -> 98 in the linear alpha
    // channel. Half intensity rounds to 188 in the sRGB channel.
    near(
        read(&gpu, &second)[0],
        expected(0.502_886, 98. / 255.),
        0.001,
    );
    near(read(&gpu, &cleared)[0], [0.; 4], 0.0);
    near(
        read(&gpu, &ramp)[0],
        // Two 4/255 ticks integrate red at 2/s and alpha at 6/s.
        expected(0.063_01, 48. / 255.),
        0.0001,
    );
}

#[test]
fn particles_bilinear_premultiplied_then_empty_and_resized() {
    let gpu = GpuContext::new(None).unwrap();
    let mut pass = ScreenParticlesCombinePass::new(&gpu, HDR_FORMAT);
    let blit = TextureBlitter::new(&gpu.device, HDR_FORMAT);
    let sprite = hdr(&gpu, 2, 1, &[[2., 0., 0., 0.5], [0., 0., 0., 0.5]]);
    let scene = hdr(&gpu, 4, 3, &[[0., 1., 0., 1.]; 12]);
    let small = hdr(&gpu, 1, 1, &[[1.; 4]]);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    pass.encode(&gpu, &mut enc, &scene, |enc, dest| {
        assert_eq!(dest.texture().size(), sprite.texture().size());
        blit.copy(&gpu.device, enc, &sprite, dest);
    });
    pass.encode(&gpu, &mut enc, &scene, |_, _| {});
    pass.encode(&gpu, &mut enc, &small, |_, v| {
        assert_eq!(v.texture().size(), small.texture().size());
    });
    gpu.queue.submit([enc.finish()]);
    for (i, pixel) in read(&gpu, &scene).into_iter().enumerate() {
        near(pixel, [[2., 1.5, 0.5, 0.][i % 4], 0.5, 0., 0.75], 0.001);
    }
    assert_eq!(read(&gpu, &small)[0], [1.; 4]);
}

#[test]
fn sight_resolves_impulse_filters_both_axes_and_respects_stencil_and_bias() {
    let gpu = GpuContext::new(None).unwrap();
    let mut pass = IronSightBlurPass::new(&gpu);
    // A single off-center pixel resolves to 1 in quarter texel (5,5).
    let mut image = vec![[0., 0., 0., 1.]; 44 * 44];
    image[20 * 44 + 20][0] = 16.;
    let scene = hdr(&gpu, 44, 44, &image);
    let mut mask = vec![0u8; 44 * 44];
    mask[20 * 44 + 20] = 3;
    mask[21 * 44 + 21] = 1;
    let stencil = upload(&gpu, 44, 44, wgpu::TextureFormat::R8Uint, &mask);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    pass.encode(&gpu, &mut enc, &scene, &stencil, 0.5);
    gpu.queue.submit([enc.finish()]);
    let pixels = read(&gpu, &scene);
    assert_eq!(pixels[20 * 44 + 20], [16., 0., 0., 1.]);
    // Pixel 21.5 is 1/8 texel from center, 25.5 is 1/8 from the next.
    let adjacent = 0.296_042 * (2.0 - 1.182_425);
    let center = (7.0 * 0.399_050 + adjacent) / 8.0;
    let next = (0.399_050 + 7.0 * adjacent) / 8.0;
    for (x, y, value) in [
        (21, 21, center * center),
        (25, 21, center * next),
        (21, 25, center * next),
        (25, 25, next * next),
        (0, 0, 0.),
    ] {
        near(pixels[y * 44 + x], [value * 0.2, 0., 0., 0.84], 0.001);
    }
}
