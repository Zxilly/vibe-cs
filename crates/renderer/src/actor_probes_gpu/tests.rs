use glam::Vec3;
use vibe_cs_source_assets::{NativeActorLightingGrid, NativeActorProbes, NativeProbeVolume};

use super::*;

#[test]
fn rgb9e5_roundtrip_preserves_hdr_irradiance() {
    for sample in [
        [0.0, 0.0, 0.0],
        [0.25, 0.5, 1.0],
        [2.5, 1.25, 0.125],
        [12.0, 4.0, 0.5],
    ] {
        let word = encode_rgb9e5(sample);
        let decoded = decode_rgb9e5(word);
        for axis in 0..3 {
            assert!(
                (decoded[axis] - sample[axis]).abs() <= sample[axis].max(0.01) * 0.02,
                "axis={axis} orig={} dec={}",
                sample[axis],
                decoded[axis]
            );
        }
    }
}

#[test]
fn uploads_native_actor_probes_to_vulkan_and_evaluates_6_directions() {
    let gpu = GpuContext::new(None).expect("headless GPU context");
    let bgl = create_actor_probes_bgl(&gpu.device);

    // Build a 2x2x2 indoor probe volume where +Z (up) is warm ceiling light and -Z is dark floor.
    let mut words = Vec::with_capacity(8 * 6);
    for _ in 0..8 {
        words.push(encode_rgb9e5([0.2, 0.2, 0.2])); // +X
        words.push(encode_rgb9e5([0.2, 0.2, 0.2])); // +Y
        words.push(encode_rgb9e5([1.8, 1.4, 0.9])); // +Z (ceiling)
        words.push(encode_rgb9e5([0.1, 0.1, 0.1])); // -X
        words.push(encode_rgb9e5([0.1, 0.1, 0.1])); // -Y
        words.push(encode_rgb9e5([0.05, 0.05, 0.05])); // -Z (floor)
    }
    let probes = NativeActorProbes {
        volumes: vec![NativeProbeVolume {
            origin: [100.0, 200.0, 50.0],
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            scales: [1.0, 1.0, 1.0],
            mins: [-64.0, -64.0, -32.0],
            maxs: [64.0, 64.0, 32.0],
            dimensions: [2, 2, 2],
            irradiance_rgb9e5: words,
            sun_dimensions: [1, 1, 1],
            sun: vec![0], // Indoors: zero direct sun visibility.
        }],
        grid: Some(NativeActorLightingGrid {
            origin: [0.0, 0.0, 0.0],
            step: 64.0,
            dimensions: [2, 2, 2],
            data: vec![[128, 128, 128, 128]; 8],
        }),
    };

    let uploaded = ActorProbesGpu::upload(&gpu, &bgl, &probes);
    assert_eq!(uploaded.box_count, 1);
    assert!(uploaded.has_grid);
    assert_eq!(uploaded.atlas_face_dims, [2, 2, 2]);

    // Renderer Y-up point matching Source (100, 200, 50) is (100, 50, -200).
    let up_light = evaluate_probes_cpu(&probes, Vec3::new(100.0, 50.0, -200.0), Vec3::Y);
    let down_light = evaluate_probes_cpu(&probes, Vec3::new(100.0, 50.0, -200.0), Vec3::NEG_Y);
    assert!(up_light[0] > 1.5, "expected warm ceiling light, got {up_light:?}");
    assert!(down_light[0] < 0.1, "expected dark floor bounce, got {down_light:?}");
    assert_eq!(up_light[3], 0.0, "expected indoor zero sun visibility");
}

#[test]
fn cpu_probe_lookup_lifts_along_normal_like_the_gpu_shader() {
    // Two stacked cells split at Source z = 0: the lower cell sits inside floor geometry (black,
    // no sun) and the upper cell holds the real room lighting. A foot vertex 1u below the cell
    // boundary must read the room cell after the 2u normal lift used by `actor_pbr.wgsl`.
    let mut words = Vec::with_capacity(2 * 6);
    for _ in 0..6 {
        words.push(encode_rgb9e5([0.0, 0.0, 0.0]));
    }
    for _ in 0..6 {
        words.push(encode_rgb9e5([1.0, 0.75, 0.5]));
    }
    let probes = NativeActorProbes {
        volumes: vec![NativeProbeVolume {
            origin: [0.0, 0.0, 0.0],
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            scales: [1.0, 1.0, 1.0],
            mins: [-32.0, -32.0, -32.0],
            maxs: [32.0, 32.0, 32.0],
            dimensions: [1, 1, 2],
            irradiance_rgb9e5: words,
            sun_dimensions: [1, 1, 2],
            sun: vec![0, 255],
        }],
        grid: None,
    };
    assert!((super::eval::ACTOR_PROBE_NORMAL_LIFT - 2.0).abs() < f32::EPSILON);

    // Renderer Y-up (0, -1, 0) is Source z = -1 (floor cell); lifted along +Y it lands at z = +1.
    let lit = evaluate_probes_cpu(&probes, Vec3::new(0.0, -1.0, 0.0), Vec3::Y);
    assert!((lit[0] - 1.0).abs() < 1e-2, "expected room irradiance, got {lit:?}");
    assert!((lit[3] - 1.0).abs() < 1e-6, "expected room sun visibility, got {lit:?}");

    // A downward-facing normal at the same point stays inside the floor cell.
    let buried = evaluate_probes_cpu(&probes, Vec3::new(0.0, -1.0, 0.0), Vec3::NEG_Y);
    assert!(buried[0] < 1e-3, "expected floor cell irradiance, got {buried:?}");
}
