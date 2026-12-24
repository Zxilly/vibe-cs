use glam::Vec3;
use vibe_cs_source_assets::NativeSunShadow;

use super::{
    SUN_CASCADE_0_SIZE, ShadowFrameInput, ShadowSystem, create_shadow_sample_bgl,
    tests::readback_depth_slice,
};
use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    camera::{CameraRig, source_to_world},
    engine::ShadowMode,
    gpu::GpuContext,
    map_lighting_gpu::MapFullPipelines,
    smoke_gpu::{
        SMOKE_GRID_EDGE, SmokeCloudInput, SmokeTeam, SmokeVoxelRun, VolumetricSmokeSystem,
    },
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
fn smoke_projects_interpolated_depth_then_clears_after_the_last_cloud() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadow_bgl = create_shadow_sample_bgl(&gpu.device);
    let map_pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    let actor_pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let mut shadows = ShadowSystem::new(
        &gpu,
        &map_pipelines.depth_material_bgl,
        &actor_pipelines.material_bgl,
    );

    let sun_dir = Vec3::new(0.0, 1.0, 0.0); // Straight overhead sun in Y-up => Source +Z
    let sphere_runs = build_dense_smoke_sphere_runs(7.0);
    let origin = [0.0, 0.0, 72.0];
    let mut rig = CameraRig::default();
    rig.set_orbit_target(Vec3::new(0.0, 20.0, 0.0), 0.0, 0.4, 120.0, false);
    let cam = rig.matrices(16.0 / 9.0);

    let frame = ShadowFrameInput::from_engine_mode(
        ShadowMode::Sun,
        &cam,
        sun_dir,
        Some(NativeSunShadow {
            cast_shadows: true,
            angular_diameter: 0.53,
            min_roughness: 0.04,
        }),
    );
    let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);
    let mut cloud = SmokeCloudInput::procedural(77, origin, 4.0, SmokeTeam::Ct);
    let inner = build_dense_smoke_sphere_runs(3.0);
    cloud.prev_voxels = Some((inner.clone(), inner));
    cloud.curr_voxels = Some((sphere_runs.clone(), sphere_runs));
    let mut render = |sys: &mut VolumetricSmokeSystem, inputs: &[SmokeCloudInput]| {
        sys.update_clouds(&gpu.queue, inputs);
        shadows.prepare_frame(&gpu.queue, &frame);
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        shadows.render_sun_cascades(&mut enc, &[], &[], &[], None, None, Some(sys));
        gpu.queue.submit(Some(enc.finish()));
        readback_depth_slice(
            &gpu,
            shadows.sun_depth_texture(),
            SUN_CASCADE_0_SIZE,
            SUN_CASCADE_0_SIZE,
            0,
        )
    };
    let covered = |depths: &[f32]| depths.iter().filter(|&&d| d < 0.9999).count();
    cloud.field_mix = 0.0;
    let initial = render(&mut sys, std::slice::from_ref(&cloud));
    cloud.field_mix = 1.0;
    let full = render(&mut sys, std::slice::from_ref(&cloud));
    assert!(covered(&initial) > 0);
    assert!(covered(&full) > covered(&initial));
    assert_eq!(sys.atlas_upload_count(), 1);

    let center = source_to_world(origin);
    sys.add_bullet_tunnel(center - Vec3::Y * 200.0, center + Vec3::Y * 200.0, 0.1);
    let bullet = render(&mut sys, std::slice::from_ref(&cloud));
    // The directional depth pass reads the common field and the HE list.
    // A bullet only changes the view ray through this smoke.
    assert_eq!(
        full.iter()
            .zip(&bullet)
            .filter(|(x, y)| x.to_bits() != y.to_bits())
            .count(),
        0
    );
    sys.add_he_blast_hole(center, 0.5);
    let carved = render(&mut sys, std::slice::from_ref(&cloud));
    assert!(covered(&carved) < covered(&full) / 3);
    sys.clear_holes();
    let restored = render(&mut sys, std::slice::from_ref(&cloud));
    assert_eq!(covered(&restored), covered(&full));
    let cleared = render(&mut sys, &[]);
    assert_eq!(covered(&cleared), 0);
}
