use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{DynamicPropKind, NativeLocalLightKind, NativeSunShadow};
use wgpu::util::DeviceExt;

use super::{
    BAKED_SHADOW_CASCADES, DynamicPointLight, LOCAL_SHADOW_ATLAS_SIZE, LOCAL_SHADOW_TILE_SIZE,
    NEAR_STATIC_LAYER, SHADOW_SAMPLE_WGSL, SUN_CASCADE_0_SIZE, SUN_CASCADE_SIZES,
    ShadowCasterBounds, ShadowFrameInput, ShadowQuality, ShadowSystem, create_shadow_sample_bgl,
    tests::{
        assert_full_cascade_coverage, assert_sun_layer_written, make_local_light,
        readback_depth_slice,
    },
};
use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    camera::CameraRig,
    engine::ShadowMode,
    gpu::GpuContext,
    map_gpu::{DrawBucket, GpuBatch, GpuDynamicProp},
    map_lighting_gpu::{
        ExtendedDrawBucket, GpuMapMaterialExtended, MapFullPipelines, MapMaterialUniforms,
    },
    pipelines::MapVertex,
};

#[test]
fn vulkan_shadow_pipelines_consumer_shader_cache_and_depth_readback_verify() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadow_bgl = create_shadow_sample_bgl(&gpu.device);
    let map_pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    let actor_pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let mut shadows = ShadowSystem::new(
        &gpu,
        &map_pipelines.depth_material_bgl,
        &actor_pipelines.material_bgl,
    );

    // 1. Verify a real consumer shader combining `SHADOW_SAMPLE_WGSL` compiles cleanly on Vulkan!
    let consumer_src = format!(
        "{SHADOW_SAMPLE_WGSL}\n\
         @vertex fn vs_test(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {{\n\
             let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;\n\
             let y = f32(vid & 2u) * 2.0 - 1.0;\n\
             return vec4<f32>(x, y, 0.0, 1.0);\n\
         }}\n\
         @fragment fn fs_test(@builtin(position) pos: vec4<f32>) -> @builtin(frag_depth) f32 {{\n\
             if (pos.x >= 4.0) {{\n\
                 let r = vec4<f32>(0.0, 0.1, 0.55, 1.0)[u32(pos.x) - 4u];\n\
                 return csgo_env_normalization_cap(r) / 32.0;\n\
             }}\n\
             let wp = vec3<f32>(0.0, 10.0, 0.0);\n\
             let wn = vec3<f32>(0.0, 1.0, 0.0);\n\
             let sun_vis = sample_sun_shadow_csm(wp, wn, pos.xy);\n\
             let baked_vis = resolve_baked_sun_shadow(0.5, wp, wn);\n\
             let vm_vis = sample_viewmodel_world_sun_shadow(wp);\n\
             let local_vis = sample_local_shadow_atlas(0, wp, wn);\n\
             let pbr = evaluate_dynamic_point_lights_pbr(wp, wn, wn, 0.4, vec3<f32>(0.04), 1.0, 0.0, 0.0, wn);\n\
             let local = saturate((pbr.diffuse.x + pbr.specular.x) * local_vis);\n\
             return vec4<f32>(sun_vis, vm_vis, baked_vis, local)[u32(pos.x)];\n\
         }}"
    );
    let consumer_shader = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow-consumer-test-shader"),
            source: wgpu::ShaderSource::Wgsl(consumer_src.into()),
        });
    let empty_bgl = gpu
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("empty-bgl"),
            entries: &[],
        });
    let consumer_pl = gpu
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-consumer-test-pl"),
            bind_group_layouts: &[
                Some(&empty_bgl),
                Some(&empty_bgl),
                Some(&empty_bgl),
                Some(shadows.bind_group_layout()),
            ],
            immediate_size: 0,
        });
    let consumer_pipeline = gpu
        .device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow-consumer-test-pipeline"),
            layout: Some(&consumer_pl),
            vertex: wgpu::VertexState {
                module: &consumer_shader,
                entry_point: Some("vs_test"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &consumer_shader,
                entry_point: Some("fs_test"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
    let empty_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("empty-bg"),
        layout: &empty_bgl,
        entries: &[],
    });

    // 2. Build a static MapVertex caster quad using `PipelineSet::map_batch_bgl` to verify
    //    structural bind-group compatibility and actual GPU depth rendering + readback!
    let quad_verts = [
        MapVertex {
            pos: [-40.0, 20.0, -40.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
            uv2: [0.0, 0.0],
            lm_uv: [0.0, 0.0],
            tint: [255, 255, 255, 0],
            vlight: [255; 4],
            paint: [0; 4],
            vcolor: [255; 4],
            tangent: [0; 4],
        },
        MapVertex {
            pos: [40.0, 20.0, -40.0],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0, 0.0],
            uv2: [0.0, 0.0],
            lm_uv: [0.0, 0.0],
            tint: [255; 4],
            vlight: [255; 4],
            paint: [0; 4],
            vcolor: [255; 4],
            tangent: [0; 4],
        },
        MapVertex {
            pos: [40.0, 20.0, 40.0],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0, 1.0],
            uv2: [0.0, 0.0],
            lm_uv: [0.0, 0.0],
            tint: [255; 4],
            vlight: [255; 4],
            paint: [0; 4],
            vcolor: [255; 4],
            tangent: [0; 4],
        },
        MapVertex {
            pos: [-40.0, 20.0, 40.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 1.0],
            uv2: [0.0, 0.0],
            lm_uv: [0.0, 0.0],
            tint: [255, 255, 255, 0],
            vlight: [255; 4],
            paint: [0; 4],
            vcolor: [255; 4],
            tangent: [0; 4],
        },
    ];
    let quad_indices: [u32; 6] = [0, 1, 2, 0, 2, 3];
    let vb = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow-test-vb"),
            contents: bytemuck::cast_slice(&quad_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
    let ib = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow-test-ib"),
            contents: bytemuck::cast_slice(&quad_indices),
            usage: wgpu::BufferUsages::INDEX,
        });
    let mut mat_uniforms = MapMaterialUniforms::zeroed();
    mat_uniforms.model = Mat4::IDENTITY.to_cols_array_2d();
    mat_uniforms.alpha_params = [0.5, 1.0, 1.0, 0.0];
    mat_uniforms.uv_xform = [1.0, 1.0, 0.0, 0.0];
    let u_buf = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow-test-batch-u"),
            contents: bytemuck::bytes_of(&mat_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
    let fallbacks = crate::map_gpu::upload_fallback_textures(&gpu.device, &gpu.queue);
    let fallback_vol = gpu
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-test-vol3d"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let batch_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shadow-test-batch-bg"),
        layout: &map_pipelines.material_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: u_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: wgpu::BindingResource::TextureView(&fallback_vol),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 16,
                resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 17,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 18,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 19,
                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 20,
                resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view),
            },
        ],
    });
    let mut static_batch = GpuBatch {
        batch_index: 0,
        order: 0,
        overlay: false,
        vertex_buffer: vb,
        index_buffer: ib,
        index_count: 6,
        first_index: 0,
        base_vertex: 0,
        material: GpuMapMaterialExtended {
            bucket: ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble),
            no_shadow_cast: false,
            depth_bind_group: GpuMapMaterialExtended::create_depth_bind_group(
                &gpu.device,
                &map_pipelines,
                &u_buf,
                &fallbacks.white_view,
                &fallback_vol,
            ),
            uniform_buf: u_buf,
            bind_group: batch_bg,
            uniforms: mat_uniforms,
        },
    };

    let mut rig = CameraRig::default();
    rig.set_orbit_target(Vec3::new(0.0, 10.0, 0.0), 0.0, 0.45, 90.0, false);
    let cam = rig.matrices(16.0 / 9.0);
    let sun_dir = Vec3::new(0.15, 0.96, 0.22).normalize();
    let local_lights = [
        make_local_light(
            NativeLocalLightKind::Spot,
            [0.0, 0.0, 120.0],
            [0.0, 0.0, -1.0],
            400.0,
            Some(0),
        ),
        make_local_light(
            NativeLocalLightKind::Omni,
            [0.0, 0.0, 120.0],
            [0.0, 0.0, -1.0],
            400.0,
            None,
        ),
    ];
    let casters = [ShadowCasterBounds {
        center: Vec3::new(0.0, 20.0, 0.0),
        radius: 45.0,
    }];
    let point_lights = [
        DynamicPointLight::he_detonation(Vec3::new(10.0, 30.0, 0.0), 48.0, 1.0)
            .expect("active HE light"),
        DynamicPointLight::c4_led(Vec3::new(-12.0, 6.0, 4.0), 1.0).expect("active c4 led"),
    ];
    // Frame 1: populate the world layers and the near cache for lightmapped maps.
    let mut input = ShadowFrameInput::from_engine_mode(
        ShadowMode::All,
        &cam,
        sun_dir,
        Some(NativeSunShadow {
            cast_shadows: true,
            angular_diameter: 0.53,
            min_roughness: 0.04,
        }),
    );
    input.local_lights = &local_lights;
    input.dynamic_casters = &casters;
    input.point_lights = &point_lights;

    let report1 = shadows.prepare_frame(&gpu.queue, &input);
    assert!(report1.sun_enabled);
    assert_eq!(report1.active_cascades, 4);
    assert_eq!(report1.static_redraw_needed, [true; 4]);
    assert_eq!(report1.local_shadow_count, 1);
    assert_eq!(report1.local_light_indices[0], 0);
    assert_eq!(
        (report1.omni_shadow_count, report1.omni_light_indices[0]),
        (1, 1)
    );
    assert_eq!(report1.point_light_count, 2);
    assert_full_cascade_coverage(&shadows.uniforms, &cam);

    let mut enc1 = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("shadow-test-frame1"),
        });
    let batches = std::slice::from_ref(&static_batch);
    shadows.render_sun_cascades(&mut enc1, batches, batches, &[], None, None, None);
    shadows.render_local_atlas(&mut enc1, std::slice::from_ref(&static_batch), &[], None);
    gpu.queue.submit(Some(enc1.finish()));

    let static_depth = shadows.static_sun_depth_texture();
    for (layer, viewport) in SUN_CASCADE_SIZES.into_iter().enumerate() {
        assert_sun_layer_written(&gpu, static_depth, layer, viewport);
    }
    for c in 0..BAKED_SHADOW_CASCADES {
        assert_sun_layer_written(
            &gpu,
            static_depth,
            NEAR_STATIC_LAYER + c,
            SUN_CASCADE_0_SIZE,
        );
    }

    // Read back local 2x2 atlas (full 1024x1024 Depth32Float) and verify quadrant 0 has depth < 1.0!
    let local_depths = readback_depth_slice(
        &gpu,
        shadows.local_depth_texture(),
        LOCAL_SHADOW_ATLAS_SIZE,
        LOCAL_SHADOW_ATLAS_SIZE,
        0,
    );
    let mut min_local_depth = 1.0_f32;
    let mut written_local_texels = 0usize;
    for y in 0..LOCAL_SHADOW_TILE_SIZE as usize {
        for x in 0..LOCAL_SHADOW_TILE_SIZE as usize {
            let d = local_depths[y * LOCAL_SHADOW_ATLAS_SIZE as usize + x];
            if d < min_local_depth {
                min_local_depth = d;
            }
            if d < 0.999 {
                written_local_texels += 1;
            }
        }
    }
    assert!(
        min_local_depth < 0.99 && written_local_texels > 50,
        "expected caster depth < 1.0 in local atlas slot 0, got min={min_local_depth} count={written_local_texels}"
    );
    // Omni caster 0 face -Y (tile 4 + 3 = 7, pixel origin 1536x512) must receive the caster below the light.
    let omni_written = (512..1024)
        .flat_map(|y| (1536..2048).map(move |x| (x, y)))
        .filter(|&(x, y)| local_depths[y * LOCAL_SHADOW_ATLAS_SIZE as usize + x] < 0.99)
        .count();
    assert!(
        omni_written > 50,
        "omni -Y face tile must receive caster depth, got {omni_written}"
    );

    // The first four pixels exercise receivers, the remaining four sample
    // the shared per-view reflection cap at both ends and across its ramp.
    let probe_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shadow-consumer-probe-rt"),
        size: wgpu::Extent3d {
            width: 8,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let probe_view = probe_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let probe = |shadows: &ShadowSystem| {
        let mut enc_sample = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc_sample.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow-consumer-probe-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &probe_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&consumer_pipeline);
            pass.set_bind_group(0, &empty_bg, &[]);
            pass.set_bind_group(1, &empty_bg, &[]);
            pass.set_bind_group(2, &empty_bg, &[]);
            pass.set_bind_group(3, shadows.bind_group(), &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit(Some(enc_sample.finish()));
        let values = readback_depth_slice(&gpu, &probe_tex, 8, 1, 0);
        for (&sample, expected) in values[4..].iter().zip([1.0, 1.0, 16.5, 32.0]) {
            let cap = sample * 32.0;
            assert!((cap - expected).abs() < 1e-5, "IBL cap {cap} != {expected}");
        }
        [values[0], values[1], values[2]]
    };
    assert_eq!(
        probe(&shadows),
        [0.0, 0.0, 0.0],
        "static quad covers all receivers"
    );

    // Frame 2: small camera move inside cache margin -> static cache HIT!
    rig.set_orbit_target(Vec3::new(1.5, 10.0, -1.0), 0.0, 0.45, 90.0, false);
    let cam2 = rig.matrices(16.0 / 9.0);
    input.camera = &cam2;
    let report2 = shadows.prepare_frame(&gpu.queue, &input);
    assert_eq!(
        report2.static_redraw_needed, [false; 4],
        "expected static cache hit on tiny camera nudge"
    );

    // Frame 3: rotating sun or moving camera far away -> invalidates static cache!
    input.sun_dir = Vec3::new(-0.35, 0.85, 0.4).normalize();
    let report3 = shadows.prepare_frame(&gpu.queue, &input);
    assert_eq!(
        report3.static_redraw_needed, [true; 4],
        "expected static cache invalidation when sun moves"
    );
    // A foliage quad with alpha rising from 0 to 1 crosses the 0.5 cutoff at
    // its midpoint. Compare its depth footprint to the projected half-area.
    static_batch.material.bucket = ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble);
    let mut enc3 = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    shadows.render_sun_cascades(
        &mut enc3,
        &[],
        std::slice::from_ref(&static_batch),
        &[],
        None,
        None,
        None,
    );
    gpu.queue.submit(Some(enc3.finish()));
    let depth = shadows.static_sun_depth_texture();
    let near_writes = |texture: &wgpu::Texture, layer: usize| {
        readback_depth_slice(
            &gpu,
            texture,
            SUN_CASCADE_0_SIZE,
            SUN_CASCADE_0_SIZE,
            layer as u32,
        )
        .into_iter()
        .filter(|&z| z < 1.0)
        .count()
    };
    assert_eq!(
        near_writes(depth, 0),
        0,
        "lightmapped geometry must only write the near cache"
    );
    for c in 0..BAKED_SHADOW_CASCADES {
        let leaves = near_writes(depth, NEAR_STATIC_LAYER + c) as f32;
        let params = shadows.uniforms().sun_cascade_params[c];
        let texel_world = params[0] * params[2];
        let expected = 0.5 * 80.0 * 80.0 * input.sun_dir.y.abs() / texel_world.powi(2);
        assert!(
            (leaves - expected).abs() < expected * 0.01,
            "expected half-card cutout in cascade {c}, got {leaves} instead of {expected}"
        );
    }

    // A new map invalidates the previous depth even when its sole material
    // opts out of shadow casting. Fast mode uses just the first cascade.
    input.quality = ShadowQuality::Fast;
    input.map_generation += 1;
    static_batch.material.no_shadow_cast = true;
    let report_fast = shadows.prepare_frame(&gpu.queue, &input);
    assert_eq!(report_fast.active_cascades, 1);
    assert!((shadows.uniforms().sun_right_mode[3] - 1.0).abs() < 1e-6);
    let mut enc4 = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    shadows.render_sun_cascades(
        &mut enc4,
        &[],
        std::slice::from_ref(&static_batch),
        &[],
        None,
        None,
        None,
    );
    gpu.queue.submit(Some(enc4.finish()));
    assert_eq!(
        near_writes(shadows.static_sun_depth_texture(), NEAR_STATIC_LAYER),
        0
    );
    assert_eq!(
        probe(&shadows),
        [1.0, 1.0, 0.5],
        "open sky retains the baked mask"
    );

    // Draw the same quad into the dynamic layer shared with the POV body.
    // Its shadow must remain on the world without obscuring the viewmodel.
    static_batch.material.no_shadow_cast = false;
    static_batch.material.bucket = ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble);
    let prop = GpuDynamicProp {
        entity_index: 0,
        kind: DynamicPropKind::Breakable,
        name: None,
        pivot_source: [0.0; 3],
        pivot_world: Vec3::ZERO,
        initially_visible: true,
        initial_angles: [0.0; 3],
        visible: true,
        current_angles: [0.0; 3],
        angular_velocity: None,
        burst_center_local: Vec3::ZERO,
        burst_half_extents: Vec3::ZERO,
        replay_entity: None,
        batches: vec![static_batch],
    };
    let mut enc5 = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    shadows.render_sun_cascades(&mut enc5, &[], &[], &[prop], None, None, None);
    gpu.queue.submit(Some(enc5.finish()));
    assert_eq!(
        probe(&shadows),
        [0.0, 1.0, 0.5],
        "dynamic shadow reaches the world only"
    );

    input.quality = ShadowQuality::Off;
    let report_off = shadows.prepare_frame(&gpu.queue, &input);
    assert!(!report_off.sun_enabled);
    assert_eq!(report_off.active_cascades, 0);
    assert_eq!(report_off.local_shadow_count, 0);
    assert!((shadows.uniforms().sun_right_mode[3] - 0.0).abs() < 1e-6);
}
