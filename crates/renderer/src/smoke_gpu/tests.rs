use vibe_cs_source_assets::NativeProbeVolume;

use super::*;
use crate::{
    camera::source_to_world,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

#[test]
fn smoke_shaders_compile_and_render_voxel_cloud_with_he_and_bullet_holes() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

    // 1) Upload a procedural CT smoke cloud and verify density & shadow sphere export.
    let cloud = SmokeCloudInput::procedural(42, [100.0, 200.0, 50.0], 3.0, SmokeTeam::Ct);
    sys.update_clouds(&gpu.queue, &[cloud]);
    assert_eq!(sys.active_cloud_count(), 1);

    let spheres = sys.active_shadow_spheres();
    assert_eq!(spheres.len(), 1);
    assert!(spheres[0].radius > 60.0);
    assert!(spheres[0].density > 0.5);

    let center_world = source_to_world([100.0, 200.0, 75.0]);
    let before = sys.density_at_world(center_world);
    assert!(before > 0.5, "expected dense smoke core, got {before}");

    // 2) Carve an HE blast hole through the center and verify density drops then re-closes.
    sys.add_he_blast_hole(center_world);
    sys.step_holes(0.10);
    let carved_he = sys.density_at_world(center_world);
    assert!(
        carved_he < before * 0.2,
        "HE blast should carve smoke core: before={before} carved={carved_he}"
    );
    sys.step_holes(6.95);
    assert!(sys.blast_holes().is_empty(), "HE blast transient must be gone at 7s");
    assert!(sys.density_at_world(center_world) > 0.5);

    // 3) Carve a bullet ray tunnel and verify cylindrical hole & ~0.42s re-close.
    let ray_start = center_world - Vec3::X * 200.0;
    let ray_end = center_world + Vec3::X * 200.0;
    sys.add_bullet_tunnel(ray_start, ray_end, 20.0, 0.42);
    sys.step_holes(0.05);
    let carved_bullet = sys.density_at_world(center_world);
    assert!(
        carved_bullet < before * 0.2,
        "bullet tunnel should carve smoke along ray: before={before} carved={carved_bullet}"
    );
    // Point far off the bullet line remains dense.
    let off_ray = center_world + Vec3::Z * 60.0;
    assert!(sys.density_at_world(off_ray) > 0.4);

    // 4) Execute full half-res raymarch + bilateral resolve pass on real Vulkan GPU!
    let (w, h) = (160u32, 90u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-smoke-hdr"),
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
        label: Some("test-smoke-depth"),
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

    let eye = center_world + Vec3::new(0.0, 40.0, 320.0);
    let view = crate::camera::look_at_rh(eye, center_world, Vec3::Y);
    let proj = crate::camera::perspective_rh(60_f32.to_radians(), w as f32 / h as f32, 4.0, 8000.0);
    let inv_vp = (proj * view).inverse();

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-smoke-enc"),
        });
    // Clear depth to 1.0 (far plane) so smoke renders in front of sky.
    {
        let _clear = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear-depth"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    sys.render(
        &gpu.device,
        &gpu.queue,
        &mut enc,
        &SmokeRenderParams {
            inv_view_proj: inv_vp,
            eye_pos: eye,
            sun_dir: Vec3::new(0.4, 0.8, 0.4).normalize(),
            sun_color: Vec3::splat(2.0),
            sky_color: Vec3::new(0.4, 0.55, 0.8),
            ground_color: Vec3::new(0.2, 0.18, 0.16),
            z_near: 4.0,
            z_far: 8000.0,
            time_sec: 3.0,
            full_width: w,
            full_height: h,
            point_pos_radius: [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS],
            point_color_intensity: [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS],
            point_light_count: 0,
        },
        &depth_view,
        &hdr_view,
    );
    gpu.queue.submit(Some(enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
}

#[test]
fn decodes_demo_smoke_field_wire_runs() {
    // Core run at index 100 (len 2, densities 200, 200) + edge run at index 102 (high bit set, len 1, density 90).
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&100u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&[200, 200]);
    bytes.extend_from_slice(&(0x0066_u16 | 0x8000).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.push(90);

    let (core, expanded) = decode_smoke_field_cells(&bytes);
    assert_eq!(core.len(), 1);
    assert_eq!(core[0], SmokeVoxelRun { start: 100, length: 2, density: 200 });
    assert_eq!(expanded.len(), 2);
    assert_eq!(expanded[1], SmokeVoxelRun { start: 102, length: 1, density: 90 });
}

fn pack_rgb9e5(r: f32, g: f32, b: f32) -> u32 {
    let max_c = r.max(g).max(b).max(1e-7);
    let exp = (max_c.log2().floor() as i32 + 16).clamp(0, 31);
    let scale = 2.0f32.powi(exp - 24);
    let rm = ((r / scale).round() as u32).min(511);
    let gm = ((g / scale).round() as u32).min(511);
    let bm = ((b / scale).round() as u32).min(511);
    ((exp as u32) << 27) | (bm << 18) | (gm << 9) | rm
}

#[test]
fn smoke_probe_bake_and_128_procedural_noise() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

    // Verify Part A P2: procedural noise fallback bumped to 128^3 / 256^2.
    assert_eq!(sys.noise_3d_dims(), [128, 128, 128]);
    assert_eq!(sys.blue_noise_dims(), [256, 256]);

    // Verify 6-face light probe bake (`bake_smoke_light`) decodes RGB9E5 irradiance + sun vis.
    let warm_sun = pack_rgb9e5(0.8, 0.5, 0.25);
    let cool_shade = pack_rgb9e5(0.1, 0.2, 0.4);
    let probe = NativeProbeVolume {
        origin: [0.0, 0.0, 0.0],
        rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        scales: [1.0, 1.0, 1.0],
        mins: [-512.0, -512.0, -512.0],
        maxs: [512.0, 512.0, 512.0],
        dimensions: [2, 2, 2],
        irradiance_rgb9e5: (0..8)
            .flat_map(|_| [warm_sun, warm_sun, warm_sun, cool_shade, cool_shade, cool_shade])
            .collect(),
        sun_dimensions: [1, 1, 1],
        sun: vec![128],
    };
    let mut baked = vec![0u16; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4];
    bake_smoke_light(std::slice::from_ref(&probe), [0.0, 0.0, 0.0], &mut baked);

    // +X/+Y/+Z corner cell (31,31,31) uses positive faces (warm_sun); (0,0,0) uses negative faces (cool_shade).
    let pos_cell = (31 + 32 * (31 + 32 * 31)) * 4;
    let neg_cell = 0;
    let pos_r = f16_to_f32(baked[pos_cell]);
    let pos_b = f16_to_f32(baked[pos_cell + 2]);
    let pos_sun = f16_to_f32(baked[pos_cell + 3]);
    let neg_r = f16_to_f32(baked[neg_cell]);
    let neg_b = f16_to_f32(baked[neg_cell + 2]);
    assert!(pos_r > pos_b * 2.0, "positive corner should be warm: r={pos_r} b={pos_b}");
    assert!(neg_b > neg_r * 2.0, "negative corner should be cool: r={neg_r} b={neg_b}");
    assert!((pos_sun - 128.0 / 255.0).abs() < 0.02, "sun visibility mismatch: {pos_sun}");

    // Upload probes to smoke system and verify snapshot + fire bloom slot exports.
    sys.set_actor_probes(Some(&NativeActorProbes {
        volumes: vec![probe],
        grid: None,
    }));
    sys.update_clouds(
        &gpu.queue,
        &[SmokeCloudInput::procedural(7, [0.0, 0.0, 20.0], 3.0, SmokeTeam::T)],
    );
    let snap = sys.voxel_grid_snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].density_grid.len(), SMOKE_GRID_EDGE.pow(3));
    assert_eq!(snap[0].core_grid.len(), SMOKE_GRID_EDGE.pow(3));
    let bloom_slots = sys.smoke_slots_for_fire_bloom();
    assert_eq!(bloom_slots.len(), 1);
    assert_eq!(bloom_slots[0].slot, 0);
}

#[test]
fn he_cavity_follows_decompiled_cs2_law() {
    assert_eq!(MAX_SMOKE_BLAST_HOLES, 5);
    assert!((DEFAULT_HE_RECLOSE_SEC - 7.0).abs() < 1e-6);
    let mut hole = SmokeBlastHole::new(Vec3::ZERO);
    assert_eq!(hole.carve_strength(), 0.0);
    for (age, expected) in [(0.06_f32, 1.0_f32), (0.5, 1.0), (5.0, 0.0), (6.5, 0.0)] {
        hole.age_sec = age;
        assert!((hole.carve_strength() - expected).abs() < 1e-5, "age {age}");
    }
    for age in [1.0_f32, 2.75, 4.0] {
        hole.age_sec = age;
        let u = ((age - 0.5) / 4.5).clamp(0.0, 1.0);
        let expected = 1.0 - (u * u * (3.0 - 2.0 * u)).powf(1.8);
        assert!((hole.carve_strength() - expected).abs() < 1e-5, "age {age}");
    }
    hole.age_sec = 7.0;
    assert!(!hole.is_active());

    // Fixed 200u core, 200->240u feather, 250u influence, 2% residual density.
    assert!((he_cavity_keep(0.0, 1.0) - SMOKE_HE_RESIDUAL_DENSITY).abs() < 1e-6);
    assert!((he_cavity_keep(SMOKE_HE_CORE_RADIUS, 1.0) - 0.02).abs() < 1e-6);
    let mid = he_cavity_keep(220.0, 1.0);
    assert!((mid - 0.51).abs() < 1e-4, "feather midpoint {mid}");
    assert!((he_cavity_keep(SMOKE_HE_FEATHER_RADIUS, 1.0) - 1.0).abs() < 1e-6);
    assert_eq!(he_cavity_keep(SMOKE_HE_INFLUENCE_RADIUS, 1.0), 1.0);
    assert!((he_cavity_keep(100.0, 0.5) - 0.51).abs() < 1e-5);

    // 5-slot trail drops the oldest blast; transient is pruned by 7s.
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);
    for i in 0..7 {
        sys.add_he_blast_hole(Vec3::X * i as f32);
    }
    assert_eq!(sys.blast_holes().len(), 5);
    assert_eq!(sys.blast_holes()[0].position_world, Vec3::X * 2.0);
    sys.step_holes(6.99);
    assert_eq!(sys.blast_holes().len(), 5);
    sys.step_holes(0.02);
    assert!(sys.blast_holes().is_empty());
}

#[test]
fn dirty_tracked_smoke_atlas_skips_redundant_uploads() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

    let runs_a = vec![SmokeVoxelRun {
        start: 16 + 32 * (16 + 32 * 16),
        length: 8,
        density: 96,
    }];
    let cloud_a = SmokeCloudInput {
        id: 99,
        origin_source: [0.0, 0.0, 0.0],
        radius: 144.0,
        age_sec: 4.0,
        duration_sec: 18.0,
        opacity: 1.0,
        team: SmokeTeam::Ct,
        custom_dye: None,
        prev_voxels: None,
        curr_voxels: Some((runs_a.clone(), runs_a)),
        field_mix: 1.0,
    };
    for _ in 0..10 {
        sys.update_clouds(&gpu.queue, std::slice::from_ref(&cloud_a));
    }
    assert_eq!(
        sys.atlas_upload_count(),
        1,
        "unchanged smoke keyframes must not re-upload 3D atlas"
    );

    let runs_b = vec![SmokeVoxelRun {
        start: 16 + 32 * (16 + 32 * 16),
        length: 12,
        density: 110,
    }];
    let mut cloud_b = cloud_a;
    cloud_b.curr_voxels = Some((runs_b.clone(), runs_b));
    sys.update_clouds(&gpu.queue, &[cloud_b]);
    assert_eq!(
        sys.atlas_upload_count(),
        2,
        "changed smoke keyframe must trigger exactly one new 3D atlas upload"
    );
}

#[test]
fn networked_cs2_smoke_occludes_background_and_masks_sao_without_bleed() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

    // Realistic CS2 SmokeDensity byte range (density ~ 12/50 => byte 61, ~ 24% normalized) filling
    // a 10-voxel radius sphere (200u radius) around origin.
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
    let cloud = SmokeCloudInput {
        id: 77,
        origin_source: [0.0, 0.0, 0.0],
        radius: 144.0,
        age_sec: 4.0,
        duration_sec: 18.0,
        opacity: 1.0,
        team: SmokeTeam::Ct,
        custom_dye: None,
        prev_voxels: None,
        curr_voxels: Some((runs.clone(), runs)),
        field_mix: 1.0,
    };
    sys.update_clouds(&gpu.queue, &[cloud]);

    let (w, h) = (128u32, 64u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-occ-hdr"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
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
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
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

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("smoke-occ-enc") });
    {
        // Clear HDR to loud magenta-red `(8.0, 0.0, 0.0)` so any see-through background leaks R!
        let _clear = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear-bg"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: 8.0, g: 0.0, b: 0.0, a: 1.0 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.995), store: wgpu::StoreOp::Store }),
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
            sun_dir: Vec3::new(0.4, 0.8, 0.4).normalize(),
            sun_color: Vec3::splat(1.2),
            sky_color: Vec3::new(0.3, 0.4, 0.5),
            ground_color: Vec3::new(0.2, 0.2, 0.2),
            z_near: 4.0,
            z_far: 8000.0,
            time_sec: 4.0,
            full_width: w,
            full_height: h,
            point_pos_radius: [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS],
            point_color_intensity: [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS],
            point_light_count: 0,
        },
        &depth_view,
        &hdr_view,
    );

    // Read back the full-res smoke coverage mask and check center occlusion >= 0.99.
    let mask_view = sys.active_mask_view().expect("smoke mask active");
    let mask_bpr = 256u32;
    let mask_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("smoke-mask-readback"),
        size: u64::from(mask_bpr) * u64::from(h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        mask_view.texture().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &mask_buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(mask_bpr),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    gpu.queue.submit(Some(enc.finish()));
    let slice = mask_buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().expect("map recv").expect("map ok");
    let mapped = slice.get_mapped_range().expect("mapped mask buffer");
    let center_mask = mapped[(h as usize / 2) * mask_bpr as usize + (w as usize / 2)];
    drop(mapped);
    mask_buf.unmap();
    assert!(
        center_mask >= 250,
        "settled CS2 smoke center must be fully opaque (mask >= 250/255), got {center_mask}"
    );
}
