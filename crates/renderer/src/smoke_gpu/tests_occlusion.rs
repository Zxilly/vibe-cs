use glam::Vec3;

use super::*;
use crate::{
    camera::CameraRig,
    engine::ShadowMode,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    shadows_gpu::ShadowFrameInput,
};

#[test]
fn networked_cs2_smoke_occludes_background_and_rolls_over_time() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut shadows = super::tests_csm::test_shadow_system(&gpu);
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

    // Realistic CS2 SmokeDensity byte range (density ~ 12.5/50 => byte 64) filling a sphere.
    let mut runs = Vec::new();
    for z in 8..24usize {
        for y in 8..24usize {
            for x in 8..24usize {
                let dx = x as f32 - 15.5;
                let dy = y as f32 - 15.5;
                let dz = z as f32 - 15.5;
                if dx * dx + dy * dy + dz * dz <= 64.0 {
                    runs.push(SmokeVoxelRun {
                        start: (x + 32 * (y + 32 * z)) as u16,
                        length: 1,
                        density: 64,
                    });
                }
            }
        }
    }
    let make_cloud = |clock_sec: f32| SmokeCloudInput {
        id: 77,
        origin_source: [0.0, 0.0, 0.0],
        radius: 144.0,
        age_sec: clock_sec,
        clock_sec,
        duration_sec: 18.0,
        opacity: 1.0,
        team: SmokeTeam::Ct,
        custom_dye: None,
        prev_voxels: None,
        curr_voxels: Some((runs.clone(), runs.clone())),
        field_mix: 1.0,
    };
    sys.update_clouds(&gpu.queue, &[make_cloud(4.0)]);

    let (w, h) = (128u32, 64u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-occ-hdr"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-occ-depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let eye = Vec3::new(0.0, 0.0, 340.0);
    let view = crate::camera::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
    let proj = crate::camera::perspective_rh(60_f32.to_radians(), w as f32 / h as f32, 4.0, 8000.0);
    let sun_dir = Vec3::new(0.4, 0.8, 0.4).normalize();
    let mut rig = CameraRig::default();
    rig.set_orbit_target(Vec3::ZERO, 0., 0., eye.z, false);
    let cam = rig.matrices(w as f32 / h as f32);
    let mut frame = ShadowFrameInput::from_engine_mode(ShadowMode::Sun, &cam, sun_dir, None);
    frame.has_lm_shadows = true;
    assert!(shadows.prepare_frame(&gpu.queue, &frame).sun_enabled);
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    shadows.render_sun_cascades(&mut encoder, &[], &[], &[], None, None, None);
    gpu.queue.submit(Some(encoder.finish()));
    let render_at = |sys: &mut VolumetricSmokeSystem, t: f32, red: f64| {
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smoke-occ-enc"),
            });
        {
            let _clear = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear-bg"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: red,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.995),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
        }
        sys.render(
            &gpu.device,
            &gpu.queue,
            &mut enc,
            &SmokeRenderParams {
                inv_view_proj: (proj * view).inverse(),
                eye_pos: eye,
                sun_dir,
                sun_color: Vec3::splat(1.2),
                sky_color: Vec3::new(0.3, 0.4, 0.5),
                ground_color: Vec3::new(0.2, 0.2, 0.2),
                z_near: 4.0,
                z_far: 8000.0,
                time_sec: t,
                full_width: w,
                full_height: h,
                point_pos_radius: [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS],
                point_color_intensity: [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS],
                point_light_count: 0,
            },
            &depth_view,
            &hdr_view,
            shadows.bind_group(),
        );
        gpu.queue.submit(Some(enc.finish()));
    };
    let read_tex = |tex: &wgpu::Texture, bpr: u32| -> Vec<u8> {
        let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-readback"),
            size: u64::from(bpr) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut e = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        e.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(e.finish()));
        let s = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        s.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().expect("map recv").expect("map ok");
        let bytes = s.get_mapped_range().expect("mapped buffer").to_vec();
        buf.unmap();
        bytes
    };

    // Keyframe zero contains the whole field. At the same voxel revision,
    // the visible core should expand before reaching the rim.
    let mut coverage = Vec::new();
    for age in [0.0, 0.55, 4.0] {
        sys.update_clouds(&gpu.queue, &[make_cloud(age)]);
        assert_eq!(sys.gpu_clouds[0].state[1..=2], sys.active_clouds[0].reveal);
        if age == 0.0 {
            assert_eq!(sys.active_clouds[0].reveal[1], 0.0);
            assert!(sys.density_at_world(Vec3::ZERO) <= f32::EPSILON);
        } else {
            assert!(sys.density_at_world(Vec3::ZERO) > 0.2);
            assert_eq!(sys.density_at_world(Vec3::X * 140.0) > 0.15, age > 1.0);
        }
        render_at(&mut sys, age, 8.0);
        let image = read_tex(&hdr_tex, 1024);
        coverage.push(
            image
                .as_chunks::<8>()
                .0
                .iter()
                .filter(|pixel| {
                    lighting::f16_to_f32(u16::from_le_bytes([pixel[0], pixel[1]])) < 4.0
                })
                .count(),
        );
    }
    assert!(sys.active_moments().is_some());
    assert_eq!(coverage[0], 0);
    assert!(coverage[1] > 0 && coverage[1] < coverage[2], "{coverage:?}");
    assert_eq!(sys.atlas_upload_count(), 1);
    render_at(&mut sys, 4.0, 8.0);
    let hdr_t0 = read_tex(&hdr_tex, 1024);
    render_at(&mut sys, 4.0, 0.0);
    let black_bg = read_tex(&hdr_tex, 1024);
    let center = (h as usize / 2) * 1024 + (w as usize / 2) * 8;
    let red_at =
        |image: &[u8]| lighting::f16_to_f32(u16::from_le_bytes([image[center], image[center + 1]]));
    let background_leak = (red_at(&hdr_t0) - red_at(&black_bg)).abs();
    assert!(
        background_leak < 0.18,
        "settled smoke center leaks {background_leak} HDR red from the 8.0 background"
    );

    // Advance rolling clock by 3.5s: turbulence must visibly billow/roll across the smoke surface.
    sys.update_clouds(&gpu.queue, &[make_cloud(7.5)]);
    render_at(&mut sys, 7.5, 8.0);
    let hdr_t1 = read_tex(&hdr_tex, 1024);
    // Simulate a lightmapped map with an opaque roof in the two full-size
    // world layers. No caster is present in the dynamic or ordinary layers.
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    for layer in 4..6 {
        let view = shadows
            .static_sun_depth_texture()
            .create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            });
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    gpu.queue.submit(Some(encoder.finish()));
    render_at(&mut sys, 7.5, 8.0);
    let shaded = read_tex(&hdr_tex, 1024);
    // The billowing normals can turn individual pixels away from the sun.
    // Compare the entire lit surface with the same cloud and simulation time.
    let red_sum = |image: &[u8]| {
        image
            .as_chunks::<8>()
            .0
            .iter()
            .map(|pixel| {
                f64::from(lighting::f16_to_f32(u16::from_le_bytes([
                    pixel[0], pixel[1],
                ])))
            })
            .sum::<f64>()
    };
    let (lit, shadowed) = (red_sum(&hdr_t1), red_sum(&shaded));
    assert!(
        shadowed < lit,
        "roof should shade smoke: {shadowed} vs {lit}"
    );
    sys.update_clouds(&gpu.queue, &[]);
    assert!(sys.active_moments().is_none());
    assert!(sys.prepare_moments(&gpu.device, w, h).is_none());
    let diff_bytes = hdr_t0
        .iter()
        .zip(hdr_t1.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        diff_bytes > 512,
        "advancing smoke clock_sec must visibly roll volumetric smoke turbulence, got only {diff_bytes} differing bytes"
    );
}
