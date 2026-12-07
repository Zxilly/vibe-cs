use glam::Vec3;
use vibe_cs_source_assets::NativeSunShadow;

use super::{
    LOCAL_SHADOW_ATLAS_SIZE, MAX_SMOKE_SHADOW_CASTERS, SHADOW_SAMPLE_WGSL,
    SMOKE_SHADOW_TILE_BYTES, SUN_CASCADE_0_SIZE, ShadowFrameInput, ShadowSmokeSphere,
    ShadowSmokeVoxelCaster, ShadowSystem, create_shadow_sample_bgl, project_smoke_voxels_to_tile,
    tests::readback_depth_slice,
};
use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    camera::{CameraRig, source_to_world},
    engine::ShadowMode,
    gpu::GpuContext,
    map_lighting_gpu::MapFullPipelines,
    smoke_gpu::{SMOKE_GRID_EDGE, SmokeBlastHole, SmokeBulletTunnel, SmokeVoxelRun},
};

fn build_dense_smoke_sphere_runs(radius_cells: f32) -> Vec<SmokeVoxelRun> {
    let mut runs = Vec::new();
    let edge = SMOKE_GRID_EDGE;
    let center = (edge as f32 - 1.0) * 0.5;
    let r2 = radius_cells * radius_cells;
    for z in 0..edge {
        for y in 0..edge {
            let mut x = 0;
            while x < edge {
                let dx = x as f32 - center;
                let dy = y as f32 - center;
                let dz = z as f32 - center;
                if dx * dx + dy * dy + dz * dz <= r2 {
                    let start = (x + edge * (y + edge * z)) as u16;
                    let mut len = 1u16;
                    x += 1;
                    while x < edge {
                        let dx2 = x as f32 - center;
                        if dx2 * dx2 + dy * dy + dz * dz <= r2 {
                            len += 1;
                            x += 1;
                        } else {
                            break;
                        }
                    }
                    runs.push(SmokeVoxelRun {
                        start,
                        length: len,
                        density: 220,
                    });
                } else {
                    x += 1;
                }
            }
        }
    }
    runs
}

#[test]
fn voxel_smoke_sun_shadow_16_casters_cavity_carve_and_single_occlusion_verify() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadow_bgl = create_shadow_sample_bgl(&gpu.device);
    let map_pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    let actor_pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let mut shadows = ShadowSystem::new(
        &gpu,
        &map_pipelines.material_bgl,
        &actor_pipelines.material_bgl,
    );

    let sun_dir = Vec3::new(0.0, 1.0, 0.0); // Straight overhead sun in Y-up => Source +Z
    let sphere_runs = build_dense_smoke_sphere_runs(7.0);
    let origin_src = [0.0, 0.0, 160.0];

    // 1. Verify CPU 48x48x2ch voxel projection produces dense center weight & valid depth,
    //    and that an HE SmokeBlastHole punches a transparent cavity through the center!
    let (proj_solid, tile_solid) = project_smoke_voxels_to_tile(
        origin_src,
        &sphere_runs,
        &sphere_runs,
        sun_dir,
        &[],
        &[],
    )
    .expect("solid voxel tile");
    assert_eq!(tile_solid.len(), SMOKE_SHADOW_TILE_BYTES);
    let center_px = 2 * (24 + 48 * 24);
    assert!(
        tile_solid[center_px] > 200,
        "expected dense smoke shadow core weight, got {}",
        tile_solid[center_px]
    );
    assert!(
        tile_solid[center_px + 1] > 10,
        "expected non-zero premultiplied blocker depth, got {}",
        tile_solid[center_px + 1]
    );
    assert!(proj_solid.inverse_span[0] > 0.0 && proj_solid.inverse_span[2] > 0.0);

    // A bullet tunnel piercing along the sun ray & an HE blast cavity spanning the cloud core
    // must both carve light cleanly through the center of the projected 48x48x2ch shadow tile!
    let center_w = source_to_world(origin_src);
    let tunnel = SmokeBulletTunnel {
        start_world: center_w - Vec3::Y * 220.0,
        end_world: center_w + Vec3::Y * 220.0,
        radius: 75.0,
        age_sec: 0.05,
        duration_sec: 0.42,
    };
    let (_proj_tunnel, tile_tunnel) = project_smoke_voxels_to_tile(
        origin_src,
        &sphere_runs,
        &sphere_runs,
        sun_dir,
        &[],
        &[tunnel],
    )
    .expect("tunnel-carved voxel tile");
    assert!(
        tile_tunnel[center_px] < tile_solid[center_px] / 4,
        "bullet tunnel must carve center of projected smoke shadow tile (solid={}, tunnel={})",
        tile_solid[center_px],
        tile_tunnel[center_px]
    );

    let blast = SmokeBlastHole {
        position_world: center_w,
        radius: 360.0,
        age_sec: 0.12,
        duration_sec: 0.85,
        roof_clearance: f32::INFINITY,
        roof_cover: 0.0,
    };
    let (_proj_carved, tile_carved) = project_smoke_voxels_to_tile(
        origin_src,
        &sphere_runs,
        &sphere_runs,
        sun_dir,
        &[blast],
        &[],
    )
    .expect("carved voxel tile");
    assert!(
        tile_carved[center_px] < tile_solid[center_px] / 4,
        "HE blast cavity must carve center of projected smoke shadow tile (solid={}, carved={})",
        tile_solid[center_px],
        tile_carved[center_px]
    );

    // 2. Upload 18 voxel smoke casters and verify ranking caps at MAX_SMOKE_SHADOW_CASTERS (16).
    let mut casters = Vec::new();
    for i in 0..18u64 {
        casters.push(ShadowSmokeVoxelCaster {
            id: i + 1,
            origin_source: [i as f32 * 400.0, 0.0, 160.0],
            opacity: 1.0,
            core_runs: &sphere_runs,
            expanded_runs: &sphere_runs,
            revision: 1,
        });
    }
    let mut rig = CameraRig::default();
    rig.set_orbit_target(Vec3::new(0.0, 20.0, 0.0), 0.0, 0.4, 120.0, false);
    let cam = rig.matrices(16.0 / 9.0);

    let uploaded = shadows.update_smoke_voxel_casters(
        &gpu.queue,
        sun_dir,
        Some(&cam),
        &casters,
        &[],
        &[],
    );
    assert_eq!(uploaded, MAX_SMOKE_SHADOW_CASTERS);
    assert_eq!(shadows.active_smoke_voxel_count(), 16);
    assert_eq!(shadows.uniforms().smoke_shadow_u[3], 16.0);
    assert!(
        (shadows.uniforms().local_atlas_params[0] - 1.0 / LOCAL_SHADOW_ATLAS_SIZE as f32).abs()
            < 1e-7
    );

    // 3. Verify single-occlusion (P1-1): sun cascades with smoke_spheres and NO static geometry
    //    must stay completely clear (depth == 1.0 everywhere) because smoke is NOT rasterized
    //    into the sun cascade depth map!
    let mut frame_in = ShadowFrameInput::from_engine_mode(
        ShadowMode::Sun,
        &cam,
        sun_dir,
        Some(NativeSunShadow {
            cast_shadows: true,
            angular_diameter: 0.53,
        }),
    );
    let spheres = [ShadowSmokeSphere {
        center: source_to_world(origin_src),
        radius: 140.0,
        opacity: 1.0,
    }];
    frame_in.smoke_spheres = &spheres;
    let _rep = shadows.prepare_frame(&gpu.queue, &frame_in);
    assert_eq!(
        shadows.uniforms().smoke_shadow_u[3],
        16.0,
        "prepare_frame must preserve active voxel smoke shadow state"
    );

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    shadows.render_sun_cascades(&mut enc, &[], &[], None);
    gpu.queue.submit(Some(enc.finish()));

    let sun_depths = readback_depth_slice(
        &gpu,
        shadows.sun_depth_texture(),
        SUN_CASCADE_0_SIZE,
        SUN_CASCADE_0_SIZE,
        0,
    );
    let min_depth = sun_depths.iter().copied().fold(1.0_f32, f32::min);
    assert!(
        min_depth >= 0.9999,
        "sun cascade depth must not contain rasterized smoke spheres (got min_depth={min_depth})"
    );

    // 4. Sample `evaluate_smoke_sun_occlusion` directly on Vulkan:
    //    pixel 0 = directly under smoke cloud #0 -> heavily shadowed (< 0.25)
    //    pixel 1 = far outside all clouds -> unshadowed (~1.0)
    let eval_src = format!(
        "{SHADOW_SAMPLE_WGSL}\n\
         @vertex fn vs_eval(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {{\n\
             let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;\n\
             let y = f32(vid & 2u) * 2.0 - 1.0;\n\
             return vec4<f32>(x, y, 0.0, 1.0);\n\
         }}\n\
         @fragment fn fs_eval(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {{\n\
             let under = evaluate_smoke_sun_occlusion(vec3<f32>(0.0, 0.0, 0.0));\n\
             let clear = evaluate_smoke_sun_occlusion(vec3<f32>(0.0, 0.0, 2000.0));\n\
             return vec4<f32>(under, clear, 0.0, 1.0);\n\
         }}"
    );
    let eval_mod = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke-voxel-eval-shader"),
            source: wgpu::ShaderSource::Wgsl(eval_src.into()),
        });
    let empty_bgl = gpu
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smoke-eval-empty-bgl"),
            entries: &[],
        });
    let eval_pl = gpu
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smoke-voxel-eval-pl"),
            bind_group_layouts: &[
                Some(&empty_bgl),
                Some(&empty_bgl),
                Some(&empty_bgl),
                Some(shadows.bind_group_layout()),
            ],
            immediate_size: 0,
        });
    let eval_pipe = gpu
        .device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smoke-voxel-eval-pipe"),
            layout: Some(&eval_pl),
            vertex: wgpu::VertexState {
                module: &eval_mod,
                entry_point: Some("vs_eval"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &eval_mod,
                entry_point: Some("fs_eval"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
    let empty_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("smoke-eval-empty-bg"),
        layout: &empty_bgl,
        entries: &[],
    });
    let rt = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-voxel-eval-rt"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let rt_view = rt.create_view(&wgpu::TextureViewDescriptor::default());
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("smoke-voxel-eval-staging"),
        size: 256 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc_ev = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc_ev.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("smoke-voxel-eval-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &rt_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&eval_pipe);
        pass.set_bind_group(0, &empty_bg, &[]);
        pass.set_bind_group(1, &empty_bg, &[]);
        pass.set_bind_group(2, &empty_bg, &[]);
        pass.set_bind_group(3, shadows.bind_group(), &[]);
        pass.draw(0..3, 0..1);
    }
    enc_ev.copy_texture_to_buffer(
        rt.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(4),
            },
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit(Some(enc_ev.finish()));
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().expect("map recv").expect("map ok");
    let mapped = slice.get_mapped_range().expect("mapped range");
    let under_vis = f32::from(mapped[0]) / 255.0;
    let clear_vis = f32::from(mapped[1]) / 255.0;
    drop(mapped);
    staging.unmap();
    assert!(
        under_vis < 0.25,
        "ground under dense voxel smoke must be strongly shadowed (got {under_vis})"
    );
    assert!(
        clear_vis > 0.98,
        "ground outside voxel smoke must be fully lit (got {clear_vis})"
    );
}
