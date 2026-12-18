//! `actor_pbr.wgsl` group 1 = shared map lighting layout: baked local lights + map fog
//! (968dc392 `playerMaterials.ts`) with real and fallback `GpuMapLighting`.

use vibe_cs_source_assets::NativeActorProbes;

use super::{
    GpuMapLighting, MapFullPipelines, fallback_native_lighting, tests::synthetic_lighting,
    upload_fallback_actor_lighting,
};
use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    actor_probes_gpu::{ActorProbesGpu, create_actor_probes_bgl},
    gpu::{GpuContext, pollster_block_on},
};

const ACTOR_WGSL: &str = include_str!("../shaders/actor_pbr.wgsl");

#[test]
fn actor_pbr_wgsl_declares_map_lighting_group_and_reference_paths() {
    for decl in [
        "@group(1) @binding(0) var<uniform> lighting: LightingUniforms;",
        "@group(1) @binding(6) var<storage, read> local_lights: array<GpuLocalLight>;",
        "@group(1) @binding(7) var light_cookies: texture_2d_array<f32>;",
        "@group(1) @binding(8) var fog_cube: texture_cube<f32>;",
        "@group(1) @binding(9) var<uniform> probe_params: ActorProbeUniforms;",
        "@group(1) @binding(14) var probe_sampler: sampler;",
    ] {
        assert!(ACTOR_WGSL.contains(decl), "missing `{decl}`");
    }
    // Local lights evaluated at worldPosition, fog only for world actors (playerMaterials.ts).
    assert!(ACTOR_WGSL.contains("eval_actor_local_lights(\n        world_pos, shade_n, view_dir"));
    assert!(ACTOR_WGSL.contains("evaluate_dynamic_point_lights_pbr(world_pos, shade_n, view_dir"));
    assert!(ACTOR_WGSL.contains("if (!is_viewmodel) {\n        outgoing = apply_actor_map_fog("));
    assert!(ACTOR_WGSL.contains("let has_sss = (flags & FLAG_HAS_SKIN_SSS) != 0u;"));
    // The GpuLocalLight / LightingUniforms layouts must stay identical to map_full.wgsl.
    let map = include_str!("../shaders/map_full.wgsl");
    for name in ["struct GpuLocalLight {", "struct LightingUniforms {"] {
        let body = |src: &str| {
            let at = src.find(name).expect(name);
            src[at..at + src[at..].find("};").expect("struct end")].to_string()
        };
        assert_eq!(
            body(ACTOR_WGSL),
            body(map),
            "{name} diverged from map_full.wgsl"
        );
    }
}

#[test]
fn actor_pipelines_bind_map_lighting_and_fallback_on_vulkan() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let map_pipes = MapFullPipelines::new(&gpu, &shadow_bgl);
    let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let _ = actor_pipes.variant(gpu.sample_count);
    let probes_bgl = create_actor_probes_bgl(&gpu.device);
    let probes = ActorProbesGpu::upload(&gpu, &probes_bgl, &NativeActorProbes::default());
    let real = GpuMapLighting::upload_parts(
        &gpu,
        &map_pipes,
        &synthetic_lighting(),
        None,
        None,
        Some(&probes),
    );
    let fallback = upload_fallback_actor_lighting(&gpu, &map_pipes);
    assert!(real.has_local_ibl);
    assert!(!fallback.has_local_ibl && fallback.active_local_light_count == 0);
    assert_eq!(fallback.total_local_lights, 0);
    assert_eq!(
        fallback_native_lighting().fog,
        vibe_cs_source_assets::NativeAtmosphere::default()
    );
    // Bind both groups as actor @group(1) in a pass (layout shared via create_map_lighting_bgl).
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-lighting-target"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("actor-lighting-bind"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_bind_group(1, &real.lighting_bg, &[]);
        pass.set_bind_group(1, &fallback.lighting_bg, &[]);
    }
    gpu.queue.submit([enc.finish()]);
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let err = pollster_block_on(scope.pop());
    assert!(
        err.is_none(),
        "actor map-lighting validation error: {err:?}"
    );
}
