use glam::Vec3;

use super::{
    ShadowSmokeVoxelCaster, ShadowSystem, create_shadow_sample_bgl, project_smoke_voxels_to_tile,
    tests_smoke::build_dense_smoke_sphere_runs,
};
use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    camera::source_to_world,
    gpu::GpuContext,
    map_lighting_gpu::MapFullPipelines,
    smoke_gpu::{SmokeBlastHole, SmokeBulletTunnel},
};

const EDGE: usize = 48;
const ROW: usize = 256;

fn readback_layer0(gpu: &GpuContext, shadows: &ShadowSystem) -> Vec<u8> {
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("smoke_tile_readback"),
        size: (ROW * EDGE) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_buffer(
        shadows.smoke_atlas_texture().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ROW as u32),
                rows_per_image: Some(EDGE as u32),
            },
        },
        wgpu::Extent3d {
            width: EDGE as u32,
            height: EDGE as u32,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit(Some(enc.finish()));
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let data = buf.slice(..).get_mapped_range().expect("mapped readback");
    let mut out = Vec::with_capacity(EDGE * EDGE * 2);
    for y in 0..EDGE {
        out.extend_from_slice(&data[y * ROW..y * ROW + EDGE * 2]);
    }
    out
}

#[test]
fn gpu_smoke_shadow_projection_matches_cpu_occlusion_contract_with_he_and_tunnel_carve() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadow_bgl = create_shadow_sample_bgl(&gpu.device);
    let map_pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    let actor_pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let mut shadows = ShadowSystem::new(
        &gpu,
        &map_pipelines.material_bgl,
        &actor_pipelines.material_bgl,
    );

    let sun_dir = Vec3::new(0.35, 1.0, 0.2);
    let runs = build_dense_smoke_sphere_runs(9.0);
    let origin_src = [40.0, -20.0, 200.0];
    let center_w = source_to_world(origin_src);
    // Off-center HE so the 200/240u feather crosses the cloud, plus a fresh bullet tunnel.
    let blasts = [SmokeBlastHole {
        position_world: center_w + Vec3::new(150.0, 0.0, 0.0),
        age_sec: 0.12,
    }];
    let tunnels = [SmokeBulletTunnel {
        start_world: center_w + Vec3::new(-200.0, 30.0, -60.0),
        end_world: center_w + Vec3::new(200.0, -30.0, 60.0),
        radius: 40.0,
        age_sec: 0.0,
        duration_sec: 0.42,
    }];

    let (_proj, cpu) =
        project_smoke_voxels_to_tile(origin_src, &runs, &runs, sun_dir, &blasts, &tunnels)
            .expect("cpu reference tile");
    let (_proj_solid, cpu_solid) =
        project_smoke_voxels_to_tile(origin_src, &runs, &runs, sun_dir, &[], &[])
            .expect("cpu solid tile");
    let casters = [ShadowSmokeVoxelCaster {
        id: 7,
        origin_source: origin_src,
        opacity: 1.0,
        core_runs: &runs,
        expanded_runs: &runs,
        revision: 1,
    }];
    let uploaded =
        shadows.update_smoke_voxel_casters(&gpu.queue, sun_dir, None, &casters, &blasts, &tunnels);
    assert_eq!(uploaded, 1);
    let gpu_tile = readback_layer0(&gpu, &shadows);

    let weight_sum = |t: &[u8]| t.iter().step_by(2).map(|&b| u32::from(b)).sum::<u32>();
    assert!(
        weight_sum(&cpu) < weight_sum(&cpu_solid),
        "CPU reference must carve the HE cavity"
    );
    assert!(
        weight_sum(&gpu_tile) > 0,
        "GPU projection produced an empty tile"
    );

    let mut mismatched = 0usize;
    let mut abs_sum = 0u64;
    for (g, c) in gpu_tile.iter().zip(&cpu) {
        let d = (i32::from(*g) - i32::from(*c)).unsigned_abs();
        abs_sum += u64::from(d);
        if d > 8 {
            mismatched += 1;
        }
    }
    let mean = abs_sum as f64 / cpu.len() as f64;
    let ratio = mismatched as f64 / cpu.len() as f64;
    assert!(
        ratio < 0.02 && mean < 1.5,
        "GPU tile diverges from CPU contract: {mismatched} texels > 8 ({ratio:.4}), mean {mean:.3}"
    );
}
