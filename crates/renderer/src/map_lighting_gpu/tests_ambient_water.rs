use std::collections::HashMap;

use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeAlphaMode, NativeAmbient, NativeAtmosphere, NativeBatch, NativeLighting, NativeMapScene,
    NativeMaterial, NativeParticleEmitter, NativeParticleKind, NativeWaterShader, NativeWind,
};

use super::{GpuAmbientParticles, GpuMapMaterialExtended, MapFullPipelines};
use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

#[test]
fn ambient_particles_and_flow_water_compile_and_draw_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let mut pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    pipelines.ensure_variant(&gpu, 1);

    // Profile sprites without trail metadata, plus a VPCF sprite with a 64x64 mask.
    let mask_hex = "f".repeat(4096);
    let vpcf_tex = format!(
        "particles/custom.vtex#vpcf1={{\"layers\":[{{\"style\":\"spark\",\"texture\":\"spark_mask\",\"initial\":6,\"additive\":true,\"radius\":[1.5,2.5],\"life\":[0.4,0.8]}}],\"masks\":{{\"spark_mask\":\"{mask_hex}\"}}}}"
    );
    let ambient = NativeAmbient {
        spritecards: std::collections::BTreeMap::new(),
        emitters: vec![
            NativeParticleEmitter {
                position: [0.0, 0.0, 80.0],
                angles: [0.0, 0.0, 0.0],
                effect_name: "particles/ambient_fx/rain_volume.vpcf".to_string(),
                kind: NativeParticleKind::Rain,
                bounds: Some([[-40.0, -40.0, -20.0], [40.0, 40.0, 20.0]]),
                scale: [1.0, 1.0, 1.0],
                tint: [1.0, 1.0, 1.0],
                start_active: true,
                velocity: None,
                texture: None,
                snapshot: None,
            },
            NativeParticleEmitter {
                position: [20.0, 0.0, 20.0],
                angles: [0.0, 45.0, 0.0],
                effect_name: "particles/ambient_fx/waterfall_base.vpcf".to_string(),
                kind: NativeParticleKind::Waterfall,
                bounds: None,
                scale: [1.0, 1.0, 1.0],
                tint: [0.9, 0.95, 1.0],
                start_active: true,
                velocity: None,
                texture: None,
                snapshot: None,
            },
            NativeParticleEmitter {
                position: [-15.0, 10.0, 15.0],
                angles: [0.0, 0.0, 0.0],
                effect_name: "particles/ambient_fx/vent_steam.vpcf".to_string(),
                kind: NativeParticleKind::Steam,
                bounds: None,
                scale: [1.0, 1.0, 1.0],
                tint: [1.0, 1.0, 1.0],
                start_active: true,
                velocity: None,
                texture: None,
                snapshot: None,
            },
            NativeParticleEmitter {
                position: [0.0, -10.0, 25.0],
                angles: [0.0, 0.0, 0.0],
                effect_name: "particles/ambient_fx/desert_sand.vpcf".to_string(),
                kind: NativeParticleKind::DustFog,
                bounds: None,
                scale: [1.0, 1.0, 1.0],
                tint: [1.0, 0.92, 0.8],
                start_active: true,
                velocity: None,
                texture: None,
                snapshot: None,
            },
            NativeParticleEmitter {
                position: [5.0, 5.0, 30.0],
                angles: [0.0, 0.0, 0.0],
                effect_name: "particles/ambient_fx/custom_sparks.vpcf".to_string(),
                kind: NativeParticleKind::Other,
                bounds: None,
                scale: [1.0, 1.0, 1.0],
                tint: [1.0, 0.8, 0.4],
                start_active: true,
                velocity: None,
                texture: Some(vpcf_tex),
                snapshot: None,
            },
            // Inactive emitter must be skipped!
            NativeParticleEmitter {
                position: [0.0, 0.0, 0.0],
                angles: [0.0, 0.0, 0.0],
                effect_name: "particles/ambient_fx/disabled.vpcf".to_string(),
                kind: NativeParticleKind::Steam,
                bounds: None,
                scale: [1.0, 1.0, 1.0],
                tint: [1.0, 1.0, 1.0],
                start_active: false,
                velocity: None,
                texture: None,
                snapshot: None,
            },
        ],
        ropes: Vec::new(),
        gradient_fog: None,
        wind: Some(NativeWind {
            direction: [1.0, 0.0, 0.0],
            min_speed: 12.0,
            max_speed: 28.0,
            gust_interval: [3.0, 6.0],
            gust_speed: [35.0, 60.0],
            gust_duration: 1.5,
        }),
    };

    let particles =
        GpuAmbientParticles::upload(&gpu, &pipelines, &ambient).expect("particles uploaded");
    assert_eq!(particles.emitter_count(), 5);
    // rain_volume (64) + waterfall foam (14) + spray (20) + steam (8) + sand (5) + custom sparks (6) = 117
    assert_eq!(particles.particle_count(), 117);
    // Layer 0 (default white) + Layer 1 (custom spark_mask)
    assert_eq!(particles.mask_layer_count(), 2);

    // Execute real Vulkan instanced draw of `GpuAmbientParticles` into an HDR target!
    let (w, h) = (64u32, 64u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ambient-particles-test-hdr"),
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
        label: Some("ambient-particles-test-depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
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

    let eye = Vec3::new(0.0, 40.0, 140.0);
    let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 30.0, 0.0), Vec3::Y);
    let proj = crate::camera::perspective_rh(65.0_f32.to_radians(), 1.0, 1.0, 4000.0);
    particles.update_camera_and_time(&gpu.queue, view, proj, 1.25);

    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ambient-particles-test-pass"),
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
        particles.render(&mut pass, &pipelines, 1, &gpu.device, &depth_view);
    }
    gpu.queue.submit(Some(enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let val_err = crate::gpu::pollster_block_on(scope.pop());
    assert!(
        val_err.is_none(),
        "ambient particle Vulkan validation error: {val_err:?}"
    );

    // 2. Verify flow-water `csgo_water` material uniform packing & WGSL constants.
    let flow_shader = include_str!("../shaders/map_full.wgsl");
    assert!(
        flow_shader.contains("0.02231119"),
        "missing WATER_CONFIG.flow reflectionNormalMix"
    );
    assert!(
        flow_shader.contains("0.9949874"),
        "missing WATER_CONFIG.flow reflectionRoughness"
    );
    assert!(flow_shader.contains("water_depth - 0.05") && flow_shader.contains("* 20.0"));
    assert!(flow_shader.contains("water_depth * 3.5"));

    let flow_mat = NativeMaterial {
        shader: "csgo_water".to_owned(),
        texture: None,
        tint: [1.0; 3],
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
        alpha: NativeAlphaMode::Blend,
        alpha_cutoff: 0.5,
        alpha_cutoffs: Vec::new(),
        alpha_edge_strength: None,
        opacity: 1.0,
        two_sided: true,
        dont_flip_backface_normals: false,
        no_shadow_cast: true,
        uv_scale: [1.0, 1.0],
        uv_offset: [0.0, 0.0],
        unlit: false,
        is_water: true,
        metalness: 0.0,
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
        water: Some(vibe_cs_source_assets::NativeWater {
            waves: 0,
            shader: NativeWaterShader::Flow(vibe_cs_source_assets::NativeFlowWater {
                flow_map: 0,
                noise_map: 0,
                world_position_scale: 1.0,
                world_uv_scale: 0.01,
                normal_uv_scale: 0.02,
                noise_uv_scale: 0.005,
                time_scale: 1.0,
                phase_interval: 2.0,
                scroll_distance: 0.25,
                lerp_exponent: 1.0,
                noise_strength: 0.5,
                bump_strength: 0.35,
                refraction_amount: 0.04,
                clip_adjustment: 2.0,
                depth_start: 0.0,
                depth_end: 48.0,
                refraction_tint: [0.35, 0.55, 0.45],
                reflection_direction: [0.0, 0.0, 1.0],
                reflection_color: [0.9, 0.95, 1.0],
                reflection_power: 16.0,
            }),
            debris: None,
            foam_caustics: None,
            refraction_limit: None,
            depth: 24.0,
            plane_offset: 0.0,
            glossiness: 0.5,
            max_depth: 64.0,
            fog_color: [0.1, 0.25, 0.2],
            fog_strength: 1.0,
            decay_color: [0.4, 0.6, 0.5],
            decay_strength: 1.0,
            fog_shadow_strength: 0.5,
            darkening: 0.5,
            wave_scale: [1.0, 1.0],
            direction: 0.0,
            speed: 1.0,
            iterations: 2,
            frequency_weights: [1.0, 0.5, 0.25],
            phase_offset: 0.0,
            sharpness: 0.5,
            normal_strength: 1.0,
            roughness: [0.1, 0.3],
            debris_range: [0.0, 1.0],
            debris_scale: 1.0,
            debris_sharpness: 1.0,
            debris_reflectance: 0.04,
            debris_tint: [1.0; 3],
            reflectance: 0.04,
            fresnel_exponent: 5.0,
            specular_power: 64.0,
            skybox_fade: None,
        }),
        glass: None,
        parallax: None,
        details: Vec::new(),
        self_illum: None,
        foliage: None,
        transmissive: None,
        wetness: None,
    };
    let empty_scene = NativeMapScene {
        shot_geometry: std::sync::Arc::default(),
        textures: Vec::new(),
        foliage_volumes: Vec::new(),
        materials: Vec::new(),
        batches: Vec::new(),
        visibility: None,
        dynamic_props: Vec::new(),
        lighting: NativeLighting {
            sun_direction: [0.0, 0.0, 1.0],
            sun_color: [1.0; 3],
            sky_color: [0.5; 3],
            ground_color: [0.2; 3],
            sun_shadow: None,
            tonemap: vibe_cs_source_assets::NativeTonemap {
                shoulder: 1.0,
                linear_strength: 0.30,
                linear_angle: 0.22 / 0.30,
                toe_strength: 0.06,
                toe_num: 0.0,
                toe_den: 1.0,
                scale: 2.8,
                white: 11.2,
                gain: 1.08,
            },
            exposure: 1.0,
            exposure_params: vibe_cs_source_assets::NativeExposure {
                enabled: false,
                min: 0.25,
                max: 4.0,
                speed_up: 3.0,
                speed_down: 1.5,
                bias_scale: 1.0,
                compensation: 1.0,
                metering: None,
            },
            bloom: None,
            fog: NativeAtmosphere {
                gradient: None,
                cubemap: None,
                fog_backdrop: None,
            },
            wet_weather: None,
            color_correction: None,
            lightmap: None,
            has_light_probes: false,
            actor_probes: None,
            post_volumes: Vec::new(),
            local_ibl: None,
            environment_brdf: None,
            baked_local_lights: Vec::new(),
        },
        sky: None,
        backdrop: None,
        ambient,
        report: vibe_cs_source_assets::MapSceneReport::default(),
    };
    let dummy_batch = NativeBatch {
        material: 0,
        overlay: false,
        order: 0,
        distance_fade: None,
        positions: Vec::new(),
        normals: Vec::new(),
        tangents: Vec::new(),
        uvs: Vec::new(),
        uvs2: Vec::new(),
        lightmap_uvs: Vec::new(),
        tints: Vec::new(),
        vlight: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
        sections: Vec::new(),
        visibility_runs: Vec::new(),
        has_lightmap: false,
        has_vertex_light: false,
    };
    let gpu_flow = GpuMapMaterialExtended::upload(
        &gpu,
        &pipelines,
        &empty_scene,
        &dummy_batch,
        &flow_mat,
        Mat4::IDENTITY,
        false,
        false,
        &mut HashMap::new(),
        &mut HashMap::new(),
    );
    assert_ne!(
        gpu_flow.uniforms.flags[0] & 128,
        0,
        "is_flow flag bit 7 must be set"
    );
    assert!((gpu_flow.uniforms.water_decay[0] - 0.35).abs() < 1e-6);
    assert!((gpu_flow.uniforms.water_waves0[1] - 48.0).abs() < 1e-6);
    assert!((gpu_flow.uniforms.water_ssr[3] - 16.0).abs() < 1e-6);
}
