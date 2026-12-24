use vibe_cs_source_assets::NativeProbeVolume;

use super::*;
use crate::{
    camera::source_to_world,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

#[test]
fn recorded_smoke_reveal_follows_the_volume_clock() {
    // Paired m3.x and m5.w values from the quarter and full-resolution
    // volume draws during the same Mirage B-site smoke expansion.
    for (age, expected) in [
        (0., 0.),
        (0.1, 0.),
        (0.292_724_6, 0.028_779_29),
        (0.534_667_97, 0.133_064_23),
        (0.782_959, 0.294_730_8),
        (1.179_687_5, 0.601_748_8),
        (1.425_537_1, 0.781_033_75),
        (2.131_347_7, 1.),
    ] {
        let actual = clouds::smoke_dissolve(age, 1., true);
        assert!((actual - expected).abs() < 1e-6, "age {age}: {actual}");
    }
    assert_eq!(clouds::smoke_dissolve(0.1, 1., false), 1.);
    assert_eq!(clouds::smoke_dissolve(3., 0.625, true), 0.5);
}

#[test]
fn smoke_bullet_tip_scales_with_the_receiver_distance_past_contact() {
    let mut tunnel = SmokeBulletTunnel {
        start_world: Vec3::X * 11.0,
        end_world: Vec3::X * 11.0 - Vec3::Y * 800.0,
        radius: SMOKE_BULLET_RADIUS,
        age_sec: 0.,
        duration_sec: DEFAULT_BULLET_RECLOSE_SEC,
    };
    assert_eq!(
        tunnel.segment_world(),
        (tunnel.start_world, tunnel.start_world)
    );
    // Independent MP7 muzzle-to-wall distances and segment lengths from
    // the two Mirage volume passes (D3D11 cb5, m9 and m10). The far shot
    // hits a pawn first, but the wall behind it sets the channel length.
    for (age, receiver, span) in [
        (0.013_671_875, 130.078_78, 17.784_37),
        (0.031_25, 494.071_35, 154.397_37),
        (0.090_820_31, 536.583, 487.326_37),
        (0.1, 800., 800.),
        (0.248_535_16, 494.238_04, 1_228.355_6),
        (0.810_302_73, 708.284_1, 5739.246),
    ] {
        tunnel.age_sec = age;
        tunnel.end_world = tunnel.start_world - Vec3::Y * receiver;
        let (start, tip) = tunnel.segment_world();
        assert!(start.abs_diff_eq(tunnel.start_world + Vec3::Y * (10. * age), 1e-5));
        assert!(tip.abs_diff_eq(start - Vec3::Y * span, 0.002));
    }
}

#[test]
fn smoke_shaders_compile_and_render_voxel_cloud_with_he_and_bullet_holes() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadows = super::tests_csm::test_shadow_system(&gpu);
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

    // 1) Upload a procedural CT smoke cloud and verify density and the sun draw.
    let cloud = SmokeCloudInput::procedural(42, [100.0, 200.0, 50.0], 3.0, SmokeTeam::Ct);
    sys.update_clouds(&gpu.queue, &[cloud]);
    assert_eq!(sys.active_cloud_count(), 1);

    assert_eq!(sys.sun_caster().map(|(_, count)| count), Some(1));

    let center_world = source_to_world([100.0, 200.0, 75.0]);
    let before = sys.density_at_world(center_world);
    assert!(before > 0.5, "expected dense smoke core, got {before}");

    // 2) Carve an HE blast hole through the center and verify density drops then re-closes (`smokeBlast.ts`: 3.85s).
    sys.add_he_blast_hole(center_world, 0.0);
    sys.step_holes(0.20);
    let carved_he = sys.density_at_world(center_world);
    assert!(
        carved_he < before * 0.2,
        "HE blast should carve smoke core: before={before} carved={carved_he}"
    );
    sys.step_holes(3.75);
    assert!(
        sys.blast_holes().iter().all(|h| !h.is_active()),
        "HE CPU carve must be gone at 3.85s"
    );
    assert!(sys.density_at_world(center_world) > 0.5);
    // Retained for the shader until the official 7 s window (vfx:638) closes.
    assert_eq!(sys.blast_holes().len(), 1);
    sys.step_holes(3.1);
    assert!(
        sys.blast_holes().is_empty(),
        "HE blast must be pruned after the 7 s shader window"
    );

    // 3) Carve a bullet ray tunnel and verify cylindrical hole & 1.0s re-close (`smokeBulletChannels.ts`).
    let ray_start = center_world - Vec3::X * 200.0;
    let ray_end = center_world + Vec3::X * 200.0;
    sys.add_bullet_tunnel(ray_start, ray_end, 0.05);
    sys.step_holes(0.0);
    assert!((sys.bullet_tunnels()[0].age_sec - 0.05).abs() < 1e-6);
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
        shadows.bind_group(),
    );
    gpu.queue.submit(Some(enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    sys.step_holes(0.2);
    let (start, tip) = sys.bullet_tunnels()[0].segment_world();
    assert!(start.abs_diff_eq(ray_start + Vec3::Y * 2.5, 1e-4));
    assert!(tip.abs_diff_eq(start + (ray_end - ray_start) * 2.5, 1e-4));
    sys.step_holes(0.74);
    assert_eq!(sys.bullet_tunnels().len(), 1);
    sys.step_holes(0.02);
    assert!(sys.bullet_tunnels().is_empty());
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
    assert_eq!(
        core[0],
        SmokeVoxelRun {
            start: 100,
            length: 2,
            density: 200
        }
    );
    assert_eq!(expanded.len(), 2);
    assert_eq!(
        expanded[1],
        SmokeVoxelRun {
            start: 102,
            length: 1,
            density: 90
        }
    );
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
            .flat_map(|_| {
                [
                    warm_sun, warm_sun, warm_sun, cool_shade, cool_shade, cool_shade,
                ]
            })
            .collect(),
        sun_dimensions: [1, 1, 1],
        sun: vec![128],
        edge_fade_dists: [0.0; 3],
        priority: 0,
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
    assert!(
        pos_r > pos_b * 2.0,
        "positive corner should be warm: r={pos_r} b={pos_b}"
    );
    assert!(
        neg_b > neg_r * 2.0,
        "negative corner should be cool: r={neg_r} b={neg_b}"
    );
    assert!(
        (pos_sun - 128.0 / 255.0).abs() < 0.02,
        "sun visibility mismatch: {pos_sun}"
    );

    // Upload probes to smoke system and verify the occupancy snapshot.
    let probes = Arc::new(NativeActorProbes {
        volumes: vec![probe],
        grid: None,
    });
    sys.set_actor_probes(Some(&probes));
    assert!(Arc::ptr_eq(sys.actor_probes.as_ref().unwrap(), &probes));
    sys.update_clouds(
        &gpu.queue,
        &[SmokeCloudInput::procedural(
            7,
            [0.0, 0.0, 20.0],
            3.0,
            SmokeTeam::T,
        )],
    );
    let snap = sys.voxel_grid_snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].density_grid.len(), SMOKE_GRID_EDGE.pow(3));
    assert_eq!(snap[0].core_grid.len(), SMOKE_GRID_EDGE.pow(3));
    assert_eq!(snap[0].slot, 0);
}

#[test]
fn he_cavity_follows_decompiled_cs2_law() {
    assert_eq!(MAX_SMOKE_BLAST_HOLES, 5);
    assert!((DEFAULT_HE_RECLOSE_SEC - 3.85).abs() < 1e-6);
    let mut hole = SmokeBlastHole::new(Vec3::ZERO);
    assert_eq!(hole.carve_strength(), 0.0);
    for (age, expected) in [(0.05_f32, 0.0_f32), (0.20, 1.0), (2.60, 1.0), (3.60, 0.0)] {
        hole.age_sec = age;
        assert!((hole.carve_strength() - expected).abs() < 1e-5, "age {age}");
    }
    hole.age_sec = 3.10;
    assert!(
        (hole.carve_strength() - 0.5).abs() < 1e-3,
        "refill midpoint"
    );
    hole.age_sec = 3.85;
    assert!(!hole.is_active());

    // Official w9a_smoke_volume_vrf.vfx:634,647,683: smoothstep(200, 240, d), d < 250, residual mix(d * 0.02, d, keep).
    assert!((he_cavity_keep(0.0, 1.0) - SMOKE_HE_RESIDUAL_DENSITY).abs() < 1e-6);
    assert!((he_cavity_keep(SMOKE_HE_CORE_RADIUS, 1.0) - SMOKE_HE_RESIDUAL_DENSITY).abs() < 1e-6);
    let mid = he_cavity_keep(220.0, 1.0);
    assert!(
        (mid - (SMOKE_HE_RESIDUAL_DENSITY + (1.0 - SMOKE_HE_RESIDUAL_DENSITY) * 0.5)).abs() < 1e-4,
        "feather midpoint {mid}"
    );
    assert!((he_cavity_keep(SMOKE_HE_FEATHER_RADIUS, 1.0) - 1.0).abs() < 1e-6);
    assert_eq!(he_cavity_keep(SMOKE_HE_INFLUENCE_RADIUS, 1.0), 1.0);
    assert!(
        (he_cavity_keep(100.0, 0.5) - (1.0 + (SMOKE_HE_RESIDUAL_DENSITY - 1.0) * 0.5)).abs() < 1e-5
    );

    // 5-slot trail drops the oldest blast; transient is pruned at 3.85s (`smokeBlast.ts`).
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);
    for i in 0..7 {
        sys.add_he_blast_hole(Vec3::X * i as f32, 0.0);
    }
    assert_eq!(sys.blast_holes().len(), 5);
    assert_eq!(sys.blast_holes()[0].position_world, Vec3::X * 2.0);
    sys.step_holes(6.98);
    assert_eq!(sys.blast_holes().len(), 5);
    sys.step_holes(0.04);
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
        clock_sec: 4.0,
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
fn smoke_gpu_uniform_layouts_and_bullet_radius_contract() {
    use super::types::{SmokeBulletTunnelGpu, SmokeFrameUniforms};
    use std::mem::{offset_of, size_of};

    assert_eq!(size_of::<SmokeCloudGpu>() % 16, 0);
    assert_eq!(size_of::<SmokeBulletTunnelGpu>(), 48);
    assert_eq!(offset_of!(SmokeBulletTunnelGpu, start_radius), 0);
    assert_eq!(offset_of!(SmokeBulletTunnelGpu, end_strength), 16);
    assert_eq!(offset_of!(SmokeBulletTunnelGpu, params), 32);
    assert_eq!(size_of::<SmokeFrameUniforms>() % 16, 0);
    let wgsl = include_str!("../shaders/smoke_ray.wgsl");
    assert!(
        wgsl.contains("tun.params.y"),
        "smoke_ray.wgsl must read packed bullet-tunnel radius from tun.params.y"
    );
}

#[test]
fn he_residual_at_the_receiver_attenuates_smoke_lighting_on_vulkan() {
    use crate::gpu::test_textures::{read_texture, texture};
    let gpu = GpuContext::new(None).unwrap();
    let device = &gpu.device;
    let source = include_str!("../shaders/smoke_ray.wgsl");
    let he = &source[source.find("struct HeState").unwrap()..source.find("// vfx:31447").unwrap()];
    // Sample one blast at its centre with a receiver 0..60 units away.
    let probe = r"
        const MAX_BLAST_HOLES = 1u;
        struct Blast { pos_radius: vec4f, params: vec4f }
        struct Scene { blasts: array<Blast, 1> }
        struct Frame { counts: vec4u }
        const frame = Frame(vec4u(0u, 1u, 0u, 0u));
        const scene = Scene(array<Blast,1>(Blast(vec4f(0.), vec4f(0., 3.5, 0., 0.))));
        @group(0) @binding(0) var dst: texture_storage_2d<rgba32float, write>;
        @compute @workgroup_size(16)
        fn probe(@builtin(global_invocation_id) id: vec3u) {
            let he = eval_he(vec3f(0.), 6., f32(id.x) * 4.);
            textureStore(dst, id.xy, he_surface_lighting(vec3f(3., 4., 0.), he.surface));
        }
    ";
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("HE residual receiver probe"),
        source: wgpu::ShaderSource::Wgsl(format!("{he}\n{probe}").into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("probe"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let out = texture(
        &gpu,
        "HE receiver",
        [16, 1],
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::STORAGE_BINDING,
    );
    let view = out.create_view(&wgpu::TextureViewDescriptor::default());
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    gpu.queue.submit([enc.finish()]);
    let samples = read_texture::<[f32; 4]>(&gpu, &out);
    for (i, [x, y, z, gain]) in samples.into_iter().enumerate() {
        // 3.5s is halfway through the seven-second surface ramp.
        let residual = (0.5 - i as f32 / 24.).max(0.);
        assert!(Vec3::new(x, y, z).abs_diff_eq(Vec3::new(0.6, 0.8, 0.) * (1. - residual), 1e-5));
        assert!((gain - (1. - 0.15 * (residual * 20.).min(1.))).abs() < 1e-5);
    }
}

#[test]
fn smoke_ray_uses_the_textured_volume_and_recorded_clock() {
    let wgsl = include_str!("../shaders/smoke_ray.wgsl");
    for needle in [
        "textureSampleLevel(smoke_noise_3d, linear_repeat, coord * 0.07",
        "let low = smoke_height(abs(low_uv) - drift);",
        "let high = smoke_height(high_uv);",
        "let shape = smoke_shape(uvw, basis, gradient, c.state.w,",
        "saturate(mix(tex_a, -0.05, bullet.hole))",
        "(density - 0.01) * 1.010101",
        "let lpv = sample_cloud_light(c, light_uv);",
        "let tinted = lit * c.dye_color.rgb;",
        "vec3<f32>(0.5 * (1.0 - c.light_flags.w))",
        "0.85 * mix(0.5, 2.0, acc.w)",
        "acc += layer * ((1.0 - acc.w) * max(weight - 1.0, 0.0));",
        "if (acc.w < 9.9999997e-06)",
        // vfx:517-526 bullet tunnels, vfx:636-648 HE carve.
        "* 0.05) * radius_scale)",
        "(pow(1.0 - r, 64.0) * env) * 10.0",
        "pow(1.0 - smoothstep(0.0, 2.0, dt), 128.0)",
        "smoothstep(200.0, 240.0, d + (flash * 250.0)) + pow(smoothstep(0.5, 5.0, dt), 1.8)",
    ] {
        assert!(
            wgsl.contains(needle),
            "smoke_ray.wgsl missing official term: {needle}"
        );
    }
    for heuristic in [
        "turbulence_at",
        "hg_lobe",
        "smoke_sun_phase",
        "exp2(",
        "eval_point_glow",
        "eval_he_keep",
        "NOT yet ported",
        "TB_",
        "PHASE_",
    ] {
        assert!(
            !wgsl.contains(heuristic),
            "smoke_ray.wgsl still contains heuristic {heuristic}"
        );
    }
}

#[test]
fn single_snapshot_field_without_previous_frame_is_not_erased() {
    use super::clouds::resolve_field_mix;
    // Static snapshot / exact keyframe-0 tick: no previous field and mix 0 must render the current voxels.
    let resolved = resolve_field_mix(false, 0.0);
    assert!((resolved - 1.0).abs() < f32::EPSILON);
    let (prev_density, curr_density) = (0.0_f32, 0.8_f32);
    assert!(prev_density + (curr_density - prev_density) * resolved > 0.0);
    // Genuine bloom from keyframe 0 still expands from empty; real previous fields keep their mix.
    assert!((resolve_field_mix(false, 0.3) - 0.3).abs() < f32::EPSILON);
    assert!(resolve_field_mix(true, 0.0).abs() < f32::EPSILON);
    assert!((resolve_field_mix(true, 0.6) - 0.6).abs() < f32::EPSILON);
}

/// Wave 9B-5: ray-march bounds transcribed from the official `smoke_volume` PS
/// (scratch/w9a_smoke_volume_vrf.vfx). Each constant cites its decompiled line.
#[test]
fn smoke_march_covers_the_clipped_endpoint_after_jitter() {
    let wgsl = include_str!("../shaders/smoke_ray.wgsl");
    assert!(wgsl.contains("const SMOKE_DEPTH_BIAS: f32 = 2.0;"));
    assert!(wgsl.contains("linear_z / along_z - SMOKE_DEPTH_BIAS"));
    assert!(wgsl.contains("const SMOKE_STEP: f32 = 6.0;"));
    assert!(wgsl.contains("let t_start = max(hit.x, 4.0) + jitter"));
    assert!(wgsl.contains("ceil((t_end - t_start) / SMOKE_STEP)"));
    assert!(wgsl.contains("segment_length = min(SMOKE_STEP, t_end - t);"));
    assert!(wgsl.contains("let weight = segment_length * 0.25;"));
    assert!(wgsl.contains("const OPAQUE_STOP_ALPHA: f32 = 0.991;"));
}
