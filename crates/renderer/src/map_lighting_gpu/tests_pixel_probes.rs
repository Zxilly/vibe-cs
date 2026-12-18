//! `hasPixelProbes` gating (968dc392 `mapSceneMaterials.ts`) and map_full actor-probe bindings.

use vibe_cs_source_assets::NativeActorProbes;

use super::{
    GpuMapLighting, MapFullPipelines,
    material_features::{FLAG1_PIXEL_PROBES, PixelProbeInputs, pixel_probe_gate},
    tests::synthetic_lighting,
};
use crate::{
    actor_probes_gpu::{ActorProbesGpu, create_actor_probes_bgl},
    gpu::GpuContext,
};

fn two_sided() -> PixelProbeInputs {
    PixelProbeInputs {
        two_sided: true,
        vertex_light: true,
        ..Default::default()
    }
}

#[test]
fn pixel_probes_gate_matches_reference_material_rules() {
    assert_eq!(FLAG1_PIXEL_PROBES, 1 << 23);
    assert!(pixel_probe_gate(two_sided()));
    assert!(pixel_probe_gate(PixelProbeInputs {
        foliage: true,
        vertex_light: true,
        ..Default::default()
    }));
    assert!(pixel_probe_gate(PixelProbeInputs {
        transmissive: true,
        vertex_light: true,
        ..Default::default()
    }));
    // Lightmapped surfaces keep their baked lighting.
    assert!(!pixel_probe_gate(PixelProbeInputs {
        has_lightmap: true,
        ..two_sided()
    }));
    // Reference requires a baked vertex-light term (`batch.light !== null`).
    assert!(!pixel_probe_gate(PixelProbeInputs {
        vertex_light: false,
        ..two_sided()
    }));
    // Two-sided materials that keep backface normals do not flip, so no pixel probes.
    assert!(!pixel_probe_gate(PixelProbeInputs {
        dont_flip_backface_normals: true,
        ..two_sided()
    }));
    for excluded in [
        PixelProbeInputs {
            blend: true,
            ..two_sided()
        },
        PixelProbeInputs {
            water: true,
            ..two_sided()
        },
        PixelProbeInputs {
            glass: true,
            ..two_sided()
        },
    ] {
        assert!(!pixel_probe_gate(excluded), "{excluded:?}");
    }
    // Plain one-sided opaque materials never sample per-pixel probes.
    assert!(!pixel_probe_gate(PixelProbeInputs {
        vertex_light: true,
        ..Default::default()
    }));
}

#[test]
fn map_full_lighting_group_binds_actor_probes_on_vulkan() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let mut pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    pipelines.ensure_variant(&gpu, 1);
    let probes_bgl = create_actor_probes_bgl(&gpu.device);
    let probes = ActorProbesGpu::upload(&gpu, &probes_bgl, &NativeActorProbes::default());
    let lighting_data = synthetic_lighting();
    let with_probes =
        GpuMapLighting::upload_parts(&gpu, &pipelines, &lighting_data, None, None, Some(&probes));
    let placeholder =
        GpuMapLighting::upload_parts(&gpu, &pipelines, &lighting_data, None, None, None);
    assert!(with_probes.has_local_ibl && placeholder.has_local_ibl);
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
}
