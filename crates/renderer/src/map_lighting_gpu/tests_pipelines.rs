use std::collections::HashMap;

use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeAlphaMode, NativeAmbient, NativeBatch, NativeCableMaterial, NativeMapScene,
    NativeMaterial, NativeRopeSegment, NativeSkyEffectAddress, NativeSkyEffectBlend,
    NativeSkyEffectFade, NativeSkyEffectLayer, NativeSkyEffectMask, NativeSkyEffectParams,
    NativeSkyEffects, NativeWind,
};
use wgpu::util::DeviceExt;

use super::{
    FullFrameUniforms, GpuAmbientRopes, GpuMapLighting, GpuMapMaterialExtended, GpuSkyEffects,
    MapFullPipelines, tests::synthetic_lighting,
};
use crate::{
    gpu::GpuContext,
    map_gpu::upload_fallback_textures,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT, MapVertex},
};

#[test]
fn map_full_pipelines_ibl_local_lights_sky_effects_and_ropes_compile_and_draw_on_vulkan() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let mut pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    pipelines.ensure_variant(&gpu, 1);
    let variant = pipelines.variant(1);

    let lighting_data = synthetic_lighting();
    let mut gpu_lighting =
        GpuMapLighting::upload_parts(&gpu, &pipelines, &lighting_data, None, None, None);
    assert!(gpu_lighting.has_local_ibl);
    assert!(gpu_lighting.has_brdf_lut);
    assert_eq!(gpu_lighting.probe_count, 1);
    assert_eq!(gpu_lighting.total_local_lights, 2);

    let proj = crate::camera::perspective_rh(65.0_f32.to_radians(), 16.0 / 9.0, 2.0, 10_000.0);
    let view = crate::camera::look_at_rh(
        Vec3::new(0.0, 80.0, 260.0),
        Vec3::new(0.0, 32.0, 0.0),
        Vec3::Y,
    );
    let view_proj = proj * view;
    let active =
        gpu_lighting.update_local_lights(&gpu.queue, Vec3::new(0.0, 80.0, 260.0), view_proj);
    assert_eq!(active, 2);

    // Ambient ropes test
    let ambient = NativeAmbient {
        emitters: Vec::new(),
        spritecards: std::collections::BTreeMap::new(),
        ropes: vec![NativeRopeSegment {
            particles: vec![
                [-64.0, 0.0, 96.0],
                [-20.0, 0.0, 94.0],
                [20.0, 0.0, 94.0],
                [64.0, 0.0, 96.0],
            ],
            width: 2.0,
            radius_scales: [[1.0, 1.0], [1.0, 1.0]],
            color: [0.15, 0.15, 0.15],
            node_colors: [[1.0; 3], [1.0; 3]],
            material: None,
            cable_material: Some(NativeCableMaterial {
                albedo_tint: [0.3, 0.15, 0.1],
                metalness: 0.25,
                roughness: 0.7,
                ambient_occlusion: 0.65,
                ..NativeCableMaterial::default()
            }),
        }],
        gradient_fog: None,
        wind: Some(NativeWind {
            direction: [1.0, 0.0, 0.0],
            min_speed: 10.0,
            max_speed: 35.0,
            gust_interval: [2.0, 5.0],
            gust_speed: [45.0, 75.0],
            gust_duration: 1.5,
        }),
    };
    let ropes = GpuAmbientRopes::upload(&gpu, &pipelines, &ambient).expect("ropes uploaded");
    ropes.update(
        &gpu.queue,
        view,
        proj,
        Vec3::new(0.0, 80.0, 260.0),
        128.0,
        128.0,
        Vec3::Y,
        Vec3::ONE,
        Vec3::splat(0.3),
        true,
    );

    // Sky effects test
    let empty_scene = NativeMapScene {
        shot_geometry: std::sync::Arc::default(),
        textures: Vec::new(),
        foliage_volumes: Vec::new(),
        materials: Vec::new(),
        batches: Vec::new(),
        visibility: None,
        dynamic_props: Vec::new(),
        lighting: lighting_data,
        sky: None,
        backdrop: None,
        ambient,
        report: vibe_cs_source_assets::MapSceneReport::default(),
    };
    let sky_fx_src = NativeSkyEffects {
        layers: vec![NativeSkyEffectLayer {
            material: "test_cloud".to_owned(),
            positions: vec![
                [-100.0, 0.0, 200.0],
                [100.0, 0.0, 200.0],
                [0.0, 100.0, 200.0],
            ],
            normals: vec![[0.0, 0.0, -1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            tints: vec![[255, 255, 255, 200]; 3],
            indices: vec![0, 1, 2],
            render_order: 1,
            params: NativeSkyEffectParams {
                color_texture: None,
                masks: [NativeSkyEffectMask {
                    texture: None,
                    pan_speed: [0.01, 0.0],
                    scale: [1.0, 1.0],
                }; 3],
                tint_mask: None,
                address: [
                    NativeSkyEffectAddress::Repeat,
                    NativeSkyEffectAddress::Clamp,
                ],
                color_scroll: [0.02, 0.0],
                color_boost: 1.2,
                color_tint: [1.0, 0.95, 0.9],
                opacity_scale: 0.7,
                fresnel: NativeSkyEffectFade {
                    min: 0.2,
                    max: 1.0,
                    falloff: 1.0,
                },
                fresnel_exponent: 2.0,
                fade: NativeSkyEffectFade {
                    min: 0.0,
                    max: 1.0,
                    falloff: 1.0,
                },
                fade_distance: 2000.0,
                fog_enabled: true,
                blend: NativeSkyEffectBlend::Translucent,
                two_sided: true,
                flip_backface_normals: true,
                depth_test: true,
                depth_feather: None,
            },
        }],
    };
    let mut sky_fx = GpuSkyEffects::upload(
        &gpu,
        &pipelines,
        &empty_scene,
        &sky_fx_src,
        Some(&empty_scene.lighting.fog),
        16.0,
    );
    sky_fx.update_camera(
        &gpu.queue,
        view_proj,
        proj.inverse(),
        Vec3::ZERO,
        1.0,
        128.0,
        128.0,
    );
    assert_eq!(sky_fx.layers.len(), 1);

    // Execute a real Vulkan render pass drawing sky effect + ropes into 128x128 HDR + Depth!
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-test-hdr"),
        size: wgpu::Extent3d {
            width: 128,
            height: 128,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-test-depth"),
        size: wgpu::Extent3d {
            width: 128,
            height: 128,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    // Also build a full map material + frame bind group and draw with `map_full.wgsl`!
    let fb = upload_fallback_textures(&gpu.device, &gpu.queue);
    let samp_rep = gpu
        .device
        .create_sampler(&wgpu::SamplerDescriptor::default());
    let samp_cl = gpu
        .device
        .create_sampler(&wgpu::SamplerDescriptor::default());
    let frame_u = FullFrameUniforms {
        view_proj: view_proj.to_cols_array_2d(),
        view: view.to_cols_array_2d(),
        proj: proj.to_cols_array_2d(),
        eye_pos: [0.0, 80.0, 260.0, 1.0],
        sun_dir: [0.4, 0.86, -0.3, 0.0],
        sun_color: [2.2, 2.0, 1.7, 0.0],
        sky_color: [0.4, 0.6, 0.9, 0.0],
        ground_color: [0.2, 0.18, 0.16, 0.0],
        clip_plane: [0.0, -1.0, 0.0, 1e9],
        render_params: [2.0, 1.0, 0.0, 4.0],
        shadow_mask: [1.0, 0.0, 0.0, 0.0],
        backdrop_intensity: [1.0, 1.0, 1.0, 0.0],
        opaque_info: [128.0, 128.0, 2.0, 10_000.0],
        opaque_flags: [0.0, 15.0, 1.0, 0.0],
        wind_dir_extra: [0.0, 0.0, 0.0, 0.0],
    };
    let frame_buf = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("test-full-frame-ubo"),
            contents: bytemuck::bytes_of(&frame_u),
            usage: wgpu::BufferUsages::UNIFORM,
        });
    let frame_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("test-full-frame-bg"),
        layout: &pipelines.frame_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&fb.black_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&fb.flat_normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&fb.black_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&fb.cube_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&fb.black_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&fb.white_view),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::Sampler(&samp_rep),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::Sampler(&samp_cl),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&fb.black_view),
            },
        ],
    });
    let test_mat = NativeMaterial {
        shader: "csgo_complex".to_owned(),
        texture: None,
        tint: [0.8, 0.75, 0.7],
        model_tint_amount: 0.0,
        tint_mask: None,
        normal0: None,
        normal1: None,
        normal1_uv: None,
        normal2: None,
        ao0: None,
        ao1: None,
        ao2: None,
        surface_layers: Vec::new(),
        environment_ao: Vec::new(),
        alpha: NativeAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        alpha_cutoffs: Vec::new(),
        alpha_edge_strength: None,
        opacity: 1.0,
        two_sided: false,
        dont_flip_backface_normals: false,
        no_shadow_cast: false,
        uv_scale: [1.0, 1.0],
        uv_offset: [0.0, 0.0],
        unlit: false,
        is_water: false,
        metalness: 0.1,
        metalness_texture: None,
        reflectance: 0.04,
        specular: [false; 2],
        ambient_occlusion_scale: 0.0,
        blend: None,
        blend_mask: None,
        blend_color_overlay: None,
        two_texture: None,
        scroll: [0.0, 0.0],
        animation: None,
        water: None,
        glass: None,
        parallax: None,
        details: Vec::new(),
        self_illum: None,
        foliage: None,
        transmissive: None,
        wetness: None,
    };
    let test_batch = NativeBatch {
        material: 0,
        overlay: false,
        order: 0,
        distance_fade: None,
        positions: vec![[-32.0, 0.0, 0.0], [32.0, 0.0, 0.0], [0.0, 0.0, 48.0]],
        normals: vec![[0.0, -1.0, 0.0]; 3],
        tangents: Vec::new(),
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        uvs2: Vec::new(),
        lightmap_uvs: Vec::new(),
        tints: Vec::new(),
        vlight: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        indices: vec![0, 1, 2],
        sections: Vec::new(),
        visibility_runs: Vec::new(),
        has_lightmap: false,
        has_vertex_light: false,
    };
    let mut tex_cache = HashMap::new();
    let mut vol_cache = HashMap::new();
    let gpu_mat = GpuMapMaterialExtended::upload(
        &gpu,
        &pipelines,
        &empty_scene,
        &test_batch,
        &test_mat,
        Mat4::IDENTITY,
        false,
        false,
        &mut tex_cache,
        &mut vol_cache,
    );
    let map_verts = [
        MapVertex {
            pos: [-32.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            uv2: [0.0; 2],
            lm_uv: [0.0; 2],
            tint: [255; 4],
            vlight: [128; 4],
            paint: [0; 4],
            vcolor: [255; 4],
            tangent: [0; 4],
        },
        MapVertex {
            pos: [32.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [1.0, 0.0],
            uv2: [0.0; 2],
            lm_uv: [0.0; 2],
            tint: [255; 4],
            vlight: [128; 4],
            paint: [0; 4],
            vcolor: [255; 4],
            tangent: [0; 4],
        },
        MapVertex {
            pos: [0.0, 48.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.5, 1.0],
            uv2: [0.0; 2],
            lm_uv: [0.0; 2],
            tint: [255; 4],
            vlight: [128; 4],
            paint: [0; 4],
            vcolor: [255; 4],
            tangent: [0; 4],
        },
    ];
    let map_vb = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("test-map-vb"),
            contents: bytemuck::cast_slice(&map_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
    let map_ib = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("test-map-ib"),
            contents: bytemuck::cast_slice(&[0u32, 1, 2]),
            usage: wgpu::BufferUsages::INDEX,
        });

    let shadows = crate::shadows_gpu::ShadowSystem::new(
        &gpu,
        &pipelines.depth_material_bgl,
        &pipelines.material_bgl,
    );
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("map-lighting-depth-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &frame_bg, &[]);
        pass.set_bind_group(1, &gpu_mat.depth_bind_group, &[]);
        pass.set_bind_group(2, &gpu_lighting.lighting_bg, &[]);
        pass.set_vertex_buffer(0, map_vb.slice(..));
        pass.set_index_buffer(map_ib.slice(..), wgpu::IndexFormat::Uint32);
        for pipeline in [
            &variant.depth_prepass_front,
            &variant.depth_prepass_cutout_front,
        ] {
            pass.set_pipeline(pipeline);
            pass.draw_indexed(0..3, 0, 0..1);
        }
    }
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("map-lighting-smoke-pass"),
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
        pass.set_pipeline(&variant.opaque_front);
        pass.set_bind_group(0, &frame_bg, &[]);
        pass.set_bind_group(1, &gpu_mat.bind_group, &[]);
        pass.set_bind_group(2, &gpu_lighting.lighting_bg, &[]);
        pass.set_bind_group(3, shadows.bind_group(), &[]);
        pass.set_vertex_buffer(0, map_vb.slice(..));
        pass.set_index_buffer(map_ib.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..3, 0, 0..1);

        pass.set_pipeline(&variant.sky_effect_translucent);
        let l0 = &sky_fx.layers[0];
        pass.set_bind_group(1, &l0.bind_group, &[]);
        pass.set_vertex_buffer(0, l0.vertex_buf.slice(..));
        pass.set_index_buffer(l0.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..l0.index_count, 0, 0..1);

        pass.set_pipeline(&variant.ambient_ropes);
        pass.set_bind_group(2, &ropes.bind_group, &[]);
        pass.set_bind_group(1, &gpu_lighting.lighting_bg, &[]);
        pass.set_bind_group(3, shadows.bind_group(), &[]);
        pass.set_vertex_buffer(0, ropes.vertex_buf.slice(..));
        pass.set_index_buffer(ropes.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..ropes.index_count, 0, 0..1);
    }
    gpu.queue.submit(Some(enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
}

/// Wave 9B-3: official `cables` port lives in a dedicated rope.wgsl compiled with shadow_sample.wgsl
/// at @group(3), so the sun gate uses `min(probe_sun, CSM)` (w9a_cables_vrf.vfx:812-971).
#[test]
fn rope_wgsl_is_split_from_sky_and_samples_the_csm() {
    let rope = include_str!("../shaders/rope.wgsl");
    let sky = include_str!("../shaders/sky.wgsl");
    assert!(rope.contains("fn fs_rope(") && rope.contains("fn vs_rope("));
    assert!(!sky.contains("fn fs_rope(") && !sky.contains("RopeUniforms"));
    assert!(rope.contains("let csm = sample_sun_shadow_csm(in.world_center, n, in.clip_pos.xy);"));
    assert!(rope.contains(
        "shadow = min(shadow, particle_sun_visibility(csm, length(to_eye), in.clip_pos.xy));"
    ));
    assert!(rope.contains("if (dot(l, cylinder) * shadow > 0.0)"));
    assert!(
        !rope.contains("@group(3) @binding"),
        "group 3 belongs to shadow_sample.wgsl"
    );
}

/// Wave 9B-4: official `cables` env-map IBL (w9a_cables_vrf.vfx:1302-1434) and clustered barn lights
/// (vfx:1013-1300) are evaluated in `fs_rope`. The Vulkan draw test above compiles `rope.wgsl` with wgpu.
#[test]
fn rope_wgsl_samples_local_ibl_and_clustered_local_lights() {
    let rope = concat!(
        include_str!("../shaders/rope.wgsl"),
        include_str!("../shaders/prop_lighting.wgsl"),
    );
    for binding in [
        "@group(1) @binding(1) var ibl_atlas: texture_2d<f32>;",
        "@group(1) @binding(2) var ibl_grid: texture_3d<u32>;",
        "@group(1) @binding(4) var<storage, read> ibl_probes: array<GpuReflectionProbe>;",
        "@group(1) @binding(6) var<storage, read> local_lights: array<GpuLocalLight>;",
        "@group(1) @binding(15) var<uniform> light_clusters: array<vec4<u32>, 2304>;",
    ] {
        assert!(rope.contains(binding), "missing {binding}");
    }
    assert!(rope.contains("textureSampleLevel(ibl_atlas, prop_sampler, uv, lod)"));
    assert!(rope.contains("var acc_w: f32 = 0.00999999977648258209228515625;"));
    assert!(rope.contains("if (acc_w > 0.9900000095367431640625) { break; }"));
    assert!(rope.contains("let cluster = local_light_cluster(world_pos);"));
    assert!(rope.contains("let lt = local_lights[i];"));
    assert!(rope.contains("vis = sample_local_shadow_atlas(orig_light_idx, world_pos, n);"));
    assert!(rope.contains("prop_reflection(in.world_center, n, v, roughness, ambient_irr, brdf)"));
    assert!(rope.contains("let env_ibl = prop_env_ibl(world_pos, n, v, roughness);"));
    assert!(rope.contains("sample_dynamic_ao(in.clip_pos, n) * sample_screen_sao(in.clip_pos.xy)"));
    assert!(rope.contains("min(lum / sh, csgo_env_normalization_cap(roughness))"));
    for stale in [
        "let env_cap = 1.0",
        "coverage < 0.002",
        "let gust =",
        "let sway =",
    ] {
        assert!(!rope.contains(stale));
    }
    let probes = include_str!("../actor_probes_gpu/mod.rs");
    assert!(probes.contains("mipmap_filter: wgpu::MipmapFilterMode::Linear"));
    assert!(
        rope.contains("let local_out = prop_local_lights(in.world_center, n, v, roughness, f0);")
    );
    assert!(
        !rope.contains("frame."),
        "rope pipeline has no @group(0) frame uniforms"
    );
}
