use super::*;
use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};
use bytemuck::Zeroable;
use wgpu::{TextureUsages as Usage, TextureView};

#[test]
fn mixed_shaders_validate() {
    for src in [
        include_str!("../shaders/smoke_depth_mask.wgsl"),
        include_str!("../shaders/mboit_combine.wgsl"),
        include_str!("../shaders/mboit_upsample.wgsl"),
        include_str!("../shaders/mboit_final.wgsl"),
        include_str!("../shaders/smoke_water_depth.wgsl"),
    ] {
        let module = wgpu::naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
        wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
    }
}

#[test]
fn compute_depth_weights_are_not_renormalized_and_mark_rejection() {
    let gpu = GpuContext::new(None).unwrap();
    let device = &gpu.device;
    let sys = MboitSystem::new(device, [2, 2]);
    let scene = SmokeDepthMaskPass::new(device, [2, 2]);
    let h = image(&gpu, [1, 1]);
    let q = image(&gpu, [1, 1]);
    let filter = MixedFilter {
        near: 1.,
        far: 16.,
        depth_threshold: 0.,
        joined_sigma: 1.,
    };
    for (z, expected) in [(4., (-0.5f32).exp()), (1., 0.)] {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        clear(&mut enc, &h, [-0.5, 0.5, 0., 0.]);
        clear(&mut enc, &q, [2.; 4]);
        clear(&mut enc, &scene.half.linear, [8.; 4]);
        clear(&mut enc, &scene.linear_full, [z; 4]);
        clear(&mut enc, &sys.half.zeroth, [1.; 4]);
        clear(&mut enc, &sys.half.output, [0., 1., 0., 1.]);
        for stage in [MixedStage::Moments, MixedStage::Color] {
            sys.encode_mixed_upsample(device, &mut enc, stage, &filter, &scene, &h, &q);
        }
        gpu.queue.submit(Some(enc.finish()));
        assert!((read(&gpu, &sys.resolved.zeroth)[0] - expected).abs() < 1e-5);
        let color = read(&gpu, &sys.resolved.output);
        assert_eq!(color[0], f32::from(expected == 0.));
        assert!((color[1] - expected).abs() < 0.001);
    }
}

#[test]
fn mixed_combine_preserves_mrts_and_gap_search_stops_at_three() {
    let gpu = GpuContext::new(None).unwrap();
    let device = &gpu.device;
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let sys = MboitSystem::new(device, [8, 1]);
    let high = depth(&gpu, &mut enc, [8, 1], 0.5);
    let low = depth(&gpu, &mut enc, [4, 1], 0.5);
    let h = image(&gpu, [4, 1]);
    let q = image(&gpu, [2, 1]);
    clear(&mut enc, &q, [2.; 4]);
    clear(&mut enc, &h, [-1., 1., 0., 0.]);
    clear(&mut enc, &sys.full.zeroth, [1.; 4]);
    clear(&mut enc, &sys.full.moments, [-1., 1., 0., 0.]);
    clear(&mut enc, &sys.full.extra, [1., 2., 3., 4.]);
    clear(&mut enc, &sys.half.output, [2., 1., 0., 1.]);
    sys.encode_mixed_combine(device, &mut enc, &sys.full, &sys.half);
    sys.encode_mixed_depth(device, &mut enc, &h, &q);
    let params = MixedDepth {
        inverse_view_projection: glam::Mat4::IDENTITY.to_cols_array_2d(),
        eye: [0.; 4],
        forward: [0., 0., 1., 0.],
        depth: [0., 1., 0., 1.],
        near_far: [1., 16.],
        discard_smoke_behind: 1,
        ignore_smoke_depth: 0,
    };
    for stage in [MixedStage::Moments, MixedStage::Color] {
        sys.encode_low_high(
            device,
            &mut enc,
            stage,
            &params,
            &sys.half,
            &sys.full,
            &low,
            &high,
            &sys.merged_depth,
        );
    }
    let mask = image(&gpu, [8, 1]);
    let gap = image(&gpu, [8, 1]);
    let high_result = image(&gpu, [8, 1]);
    let opaque = image(&gpu, [8, 1]);
    let mut values = [[1.; 4]; 8];
    values[0] = [0.; 4];
    upload(&gpu, &mask, &values);
    sys.encode_final(
        device,
        &mut enc,
        &sys.full.output,
        MboitFinal::CoverGaps { mask: &mask },
        &gap,
    );
    sys.encode_final(
        device,
        &mut enc,
        &sys.full.output,
        MboitFinal::Resolve {
            zeroth: &sys.full.zeroth,
            high: Some(&mask),
        },
        &high_result,
    );
    sys.encode_final(device, &mut enc, &high_result, MboitFinal::Opaque, &opaque);
    gpu.queue.submit(Some(enc.finish()));
    assert_eq!(read(&gpu, &sys.full.moments), [-1., 1.].repeat(8));
    assert_eq!(read(&gpu, &sys.full.extra), [1., 2., 3., 4.].repeat(8));
    let result = read(&gpu, &gap);
    assert_eq!(&result[12..16], &[2., 1., 0., 1.]);
    assert_eq!(&result[16..20], &[0.5, 0.5, 0.5, 1.]);
    let result = read(&gpu, &opaque);
    assert!((result[4] - (1. - (-1.0f32).exp())).abs() < 0.001);
    assert_eq!(result[7], 1.);
}

fn upload(gpu: &GpuContext, view: &TextureView, values: &[[f32; 4]]) {
    let tex = view.texture();
    let data: Vec<_> = values.iter().flat_map(|v| v.map(f32_to_f16)).collect();
    gpu.queue.write_texture(
        tex.as_image_copy(),
        bytemuck::cast_slice(&data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(tex.width() * 8),
            rows_per_image: None,
        },
        tex.size(),
    );
}

#[test]
fn water_selects_nearer_log_depth_and_tests_noise_and_empty_sentinel() {
    let gpu = GpuContext::new(None).unwrap();
    let device = &gpu.device;
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let pass = SmokeWaterDepthPass::new(device);
    let h = image(&gpu, [4, 1]);
    let q = image(&gpu, [2, 1]);
    let b0 = image(&gpu, [4, 1]);
    let noise = image(&gpu, [2, 1]);
    upload(&gpu, &h, &[[0.; 4], [-1.; 4], [2.; 4], [0.; 4]]);
    upload(&gpu, &q, &[[-0.5; 4], [2.; 4]]);
    upload(&gpu, &noise, &[[0.; 4], [1.; 4]]);
    upload(&gpu, &b0, &[[1.5; 4], [2.; 4], [2.; 4], [0.; 4]]);
    let dst = depth(&gpu, &mut enc, [8, 1], 0.);
    let params = SmokeWaterDepthParams {
        world_to_view: glam::Mat4::IDENTITY.to_cols_array_2d(),
        depth: [0., 1., 1., 16.],
        eye: [0.; 4],
        forward: [0., 0., 1., 0.],
        coefficients: [64., 1., 0., 0.],
        noise_mask: [1, 0],
        force_mixed_resolution: 1,
        padding: 0,
    };
    pass.encode(device, &mut enc, &params, &b0, &noise, &h, &q, &dst);
    gpu.queue.submit(Some(enc.finish()));
    let values = read(&gpu, &dst);
    let project = |d: f32| 64. / (d * 1.04 + 70.);
    for (v, expected) in
        values
            .iter()
            .zip([project(2.), 1., project(1.), project(1.), 1., 1., 1., 1.])
    {
        assert!((v - expected).abs() < 1e-5, "{values:?}");
    }
}

#[test]
fn scaled_depth_masks_overlap_and_volume_z_is_independent() {
    use wgpu::util::DeviceExt;
    let gpu = GpuContext::new(None).unwrap();
    let device = &gpu.device;
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let size = [5, 3];
    let atlas = device
        .create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 34,
                    height: 34,
                    depth_or_array_layers: 68,
                },
                dimension: wgpu::TextureDimension::D3,
                mip_level_count: 1,
                sample_count: 1,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: Usage::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::default(),
            &vec![255; 34 * 34 * 68 * 4],
        )
        .create_view(&wgpu::TextureViewDescriptor::default());
    let scene = depth(&gpu, &mut enc, size, 0.5);
    let pass = SmokeDepthMaskPass::new(device, size);
    let mut v = SmokeDepthParams::zeroed();
    v.inverse_view_projection[3] = [0., 0., 1., 1.];
    v.forward = [0., 0., 1., 0.];
    v.rays = [v.forward; 3];
    v.depth = [0., 1., -1. / 32., 3. / 64.];
    for i in 0..2 {
        v.min[i] = [-10., -10., 20., 2.];
        v.max[i] = [10., 10., 40., 0.];
        v.origin[i] = [0., 0., 20., i as f32];
    }
    pass.encode(device, &mut enc, &v, &scene, &atlas);
    let mut volume = SmokeVolumeDepthParams::zeroed();
    volume.eye_rays = v.rays;
    volume.projection = glam::Mat4::from_scale(Vec3::new(1., 1., 1. / 32.)).to_cols_array_2d();
    volume.state[0] = [2., 0., 1., 0.];
    volume.bias = 0.5;
    let noise = image(&gpu, [1, 1]);
    let z = depth(&gpu, &mut enc, size, 1.);
    pass.encode_volume_depth(device, &mut enc, &v, &volume, &atlas, &noise, &z);
    gpu.queue.submit(Some(enc.finish()));
    assert_eq!(read(&gpu, &pass.linear_full), vec![32.; 15]);
    for (level, n) in [(&pass.half, 6), (&pass.quarter, 2)] {
        assert_eq!(read(&gpu, &level.raw), vec![0.5; n]);
        assert_eq!(read(&gpu, &level.linear), vec![32.; n]);
        assert_eq!(read(&gpu, &level.mask), vec![3.; n]);
    }
    assert!(read(&gpu, &z).iter().all(|d| (d - 0.39375).abs() < 1e-5));
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    v.depth[3] = 1.;
    pass.encode(device, &mut enc, &v, &scene, &atlas);
    gpu.queue.submit(Some(enc.finish()));
    assert_eq!(read(&gpu, &pass.half.mask), vec![0.; 6]);
}

fn clear(enc: &mut wgpu::CommandEncoder, view: &TextureView, [r, g, b, a]: [f64; 4]) {
    let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}

fn depth(gpu: &GpuContext, enc: &mut wgpu::CommandEncoder, size: [u32; 2], z: f32) -> TextureView {
    let view = surface(
        &gpu.device,
        "test-z",
        size,
        DEPTH_FORMAT,
        Usage::RENDER_ATTACHMENT,
    );
    {
        let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(z),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    view
}

fn image(gpu: &GpuContext, size: [u32; 2]) -> TextureView {
    surface(
        &gpu.device,
        "test-color",
        size,
        HDR_FORMAT,
        Usage::RENDER_ATTACHMENT | Usage::COPY_DST,
    )
}

fn read(gpu: &GpuContext, view: &TextureView) -> Vec<f32> {
    let tex = view.texture();
    let size = tex.size();
    let stride = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(stride * size.height),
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
        size,
    );
    gpu.queue.submit(Some(enc.finish()));
    let slice = buf.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    let mut result = vec![];
    let width = size.width as usize;
    for row in bytes.chunks_exact(stride as usize) {
        if matches!(tex.format(), DEPTH_FORMAT | wgpu::TextureFormat::R32Float) {
            result.extend_from_slice(bytemuck::cast_slice::<_, f32>(&row[..width * 4]));
        } else {
            let len = width * tex.format().block_copy_size(None).unwrap() as usize;
            result.extend(
                bytemuck::cast_slice::<_, u16>(&row[..len])
                    .iter()
                    .copied()
                    .map(f16_to_f32),
            );
        }
    }
    result
}

#[test]
fn mixed_moments_and_color_add_across_odd_tile_boundaries() {
    let gpu = GpuContext::new(None).unwrap();
    let device = &gpu.device;
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let size = [9, 7];
    let system = MboitSystem::new(device, size);
    let scene = SmokeDepthMaskPass::new(device, size);
    let h = image(&gpu, [5, 4]);
    let q = image(&gpu, [3, 2]);
    clear(&mut enc, &h, [-0.5, 0.5, 0., 0.]);
    clear(&mut enc, &q, [-1., 0., 0., 0.]);
    for z in [
        &scene.linear_full,
        &scene.half.linear,
        &scene.quarter.linear,
    ] {
        clear(&mut enc, z, [16.; 4]);
    }
    for (level, value) in [
        (&system.full, 1.),
        (&system.half, 2.),
        (&system.quarter, 4.),
    ] {
        clear(&mut enc, &level.zeroth, [value; 4]);
        clear(&mut enc, &level.moments, [-value, value, 0., 0.]);
        clear(&mut enc, &level.extra, [value, 0., -value, 1.]);
        clear(&mut enc, &level.output, [value, 2. * value, 0., value]);
    }
    let filter = MixedFilter {
        near: 1.,
        far: 16.,
        depth_threshold: 0.,
        joined_sigma: 1.,
    };
    for stage in [MixedStage::Moments, MixedStage::Color] {
        system.encode_mixed_upsample(device, &mut enc, stage, &filter, &scene, &h, &q);
    }
    let dst = &system.resolved;
    let color = image(&gpu, size);
    system.encode_final(
        device,
        &mut enc,
        &dst.output,
        MboitFinal::Resolve {
            zeroth: &dst.zeroth,
            high: None,
        },
        &color,
    );
    gpu.queue.submit(Some(enc.finish()));
    assert_eq!(read(&gpu, &dst.zeroth), vec![7.; 63]);
    assert_eq!(read(&gpu, &dst.moments), [-7., 7., 0., 0.].repeat(63));
    assert_eq!(read(&gpu, &dst.extra), [7., 0., -7., 3.].repeat(63));
    assert_eq!(
        read(&gpu, &system.merged_depth),
        [-1., 0.5, 0., 0.].repeat(20)
    );
    assert_eq!(read(&gpu, &dst.output), [7., 14., 0., 7.].repeat(63));
    let a = 1.0 - (-7.0f32).exp();
    for pixel in read(&gpu, &color).as_chunks::<4>().0 {
        assert!((pixel[0] - a).abs() < 0.001 && (pixel[1] - 2. * a).abs() < 0.002);
        assert!((pixel[3] - a).abs() < 0.0005);
    }
}
