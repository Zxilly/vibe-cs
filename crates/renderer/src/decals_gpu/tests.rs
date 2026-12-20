use glam::Vec3;

use super::{
    clip_and_probes::clip_decal_to_bvh, textures::PLACEHOLDER_DECAL_RGBA,
    types::DECAL_NORMAL_OFFSET, *,
};
use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

fn sample_room_bvh() -> WorldCollisionBvh {
    // Floor at y = 0 and a back wall at z = -100 facing +Z.
    let tris = vec![
        CollisionTriangle::new(
            Vec3::new(-200.0, 0.0, -200.0),
            Vec3::new(-200.0, 0.0, 200.0),
            Vec3::new(200.0, 0.0, 200.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-200.0, 0.0, -200.0),
            Vec3::new(200.0, 0.0, 200.0),
            Vec3::new(200.0, 0.0, -200.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-200.0, 0.0, -100.0),
            Vec3::new(200.0, 0.0, -100.0),
            Vec3::new(200.0, 150.0, -100.0),
            false,
            SurfaceMaterialKind::Metal,
        ),
        CollisionTriangle::new(
            Vec3::new(-200.0, 0.0, -100.0),
            Vec3::new(200.0, 150.0, -100.0),
            Vec3::new(-200.0, 150.0, -100.0),
            false,
            SurfaceMaterialKind::Metal,
        ),
    ];
    WorldCollisionBvh::from_triangles(tris)
}

#[test]
fn a_rising_shot_can_clear_the_wall_while_its_spray_lands_on_it() {
    let bvh = sample_room_bvh();
    let start = Vec3::new(0., 90., 24.);
    let dir = Vec3::new(0., 0.75, -1.).normalize();
    assert!(bvh.raycast(start, dir, 168.).is_none());
    let hit = super::emit_blood::falling_spray_hit(&bvh, start, dir).unwrap();
    assert_eq!(hit.material, SurfaceMaterialKind::Metal);
    let time = 124. / (300. * -dir.z);
    let y = 90. + 300. * dir.y * time - 225. * time * time;
    assert!((hit.point.y - y).abs() < 0.4);
    assert!((hit.point.z + 100.).abs() < 1e-4);
    assert!(super::emit_blood::falling_spray_hit(&bvh, start, Vec3::Y).is_none());
}

#[test]
fn bvh_raycast_and_decal_ring_buffers_project_and_render_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let bvh = sample_room_bvh();
    assert_eq!(bvh.triangle_count(), 4);

    // Raycast toward metal wall at z = -100.
    let wall_hit = bvh
        .raycast(Vec3::new(0.0, 50.0, 20.0), Vec3::NEG_Z, 200.0)
        .expect("hit metal wall");
    assert!((wall_hit.point.z + 100.0).abs() < 1e-3);
    assert!(wall_hit.normal.z > 0.99);
    assert_eq!(wall_hit.material, SurfaceMaterialKind::Metal);

    let mut decals = WorldDecalSystem::new_procedural(&gpu, 1);

    // Project bullet hole onto metal wall.
    let bullet = decals
        .add_bullet_impact(
            &bvh,
            Vec3::new(0.0, 50.0, 20.0),
            Vec3::new(0.0, 50.0, -100.0),
            None,
            7,
        )
        .expect("projected bullet hole");
    assert!(bullet.normal.z > 0.99);

    // Project a lethal headshot onto the wall.
    let blood_count = decals.add_blood_splatter(
        &bvh,
        Vec3::new(0.0, 56.0, -70.0),
        Vec3::NEG_Z,
        100.0,
        true,
        true,
        11,
    );
    assert_eq!(blood_count, 2);
    for (density, tile) in [(0.55, 3.), (1., 4.)] {
        assert!(
            decals
                .blood_ring
                .iter()
                .flat_map(|entry| &entry.vertices)
                .any(|v| v.params[3] == density && v.proj_aux[3].abs() == tile)
        );
    }

    // Project HE scorch onto concrete floor.
    let scorch = decals
        .add_he_scorch(&bvh, Vec3::new(10.0, 12.0, 0.0), 48.0, 19)
        .expect("projected HE scorch");
    assert!(scorch.normal.y > 0.99);

    // Verify bounded ring buffer cap for bullet holes (256) with distinct quantized wall cells.
    for i in 0..300u32 {
        let x = -150.0 + (i % 30) as f32 * 4.0;
        let y = 20.0 + (i / 30) as f32 * 4.0;
        decals.add_bullet_impact(
            &bvh,
            Vec3::new(x, y, 20.0),
            Vec3::new(x, y, -100.0),
            None,
            i,
        );
    }
    assert_eq!(decals.counts().0, MAX_BULLET_DECALS);

    let glass = decals
        .add_bullet_impact(
            &bvh,
            Vec3::new(8.0, 50.0, 20.0),
            Vec3::new(8.0, 50.0, -100.0),
            Some(SurfaceMaterialKind::Glass),
            19,
        )
        .expect("projected glass chip");
    let glass_vertices = &decals.bullet_ring.back().unwrap().vertices;
    assert!(
        glass_vertices
            .iter()
            .all(|v| v.params == [6.0, glass.opacity, 0.0, glass.variant])
    );

    // Render decals onto headless Vulkan HDR + depth target.
    let (w, h) = (128u32, 128u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-decals-hdr"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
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
        label: Some("test-decals-depth"),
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

    let view = crate::camera::look_at_rh(
        Vec3::new(0.0, 60.0, 80.0),
        Vec3::new(0.0, 40.0, -100.0),
        Vec3::Y,
    );
    let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 2.0, 2000.0);
    decals.prepare(
        &gpu.queue,
        &DecalRenderParams {
            view_proj: proj * view,
            eye_pos: Vec3::new(0.0, 60.0, 80.0),
            sun_dir: Vec3::new(0.3, 0.85, 0.4).normalize(),
            sun_color: Vec3::splat(1.8),
            sky_color: Vec3::new(0.4, 0.55, 0.8),
            ground_color: Vec3::new(0.2, 0.18, 0.16),
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            pom_strength: 1.0,
            time_sec: 1.0,
        },
    );

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-decals-enc"),
        });
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test-decals-pass"),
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
        decals.render(&mut pass);
    }
    gpu.queue.submit(Some(enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());

    // Round reset clears all categories cleanly.
    decals.reset_round();
    assert_eq!(decals.counts(), (0, 0, 0));
}

#[test]
fn blood_wraps_a_bevel_only_inside_its_projector_depth() {
    let bevel = CollisionTriangle::new(
        Vec3::new(-10., -10., 10.),
        Vec3::new(10., -10., -10.),
        Vec3::new(0., 10., 0.),
        false,
        SurfaceMaterialKind::Concrete,
    );
    let bvh = WorldCollisionBvh::from_triangles(vec![bevel]);
    let clip = |slot| {
        clip_decal_to_bvh(
            &bvh,
            Vec3::ZERO,
            Vec3::Z,
            Vec3::X,
            16.,
            16.,
            false,
            [slot, 1., 0., 0.55],
            [0., 0., 0.5, 3.],
            None,
        )
        .0
    };
    assert!(clip(0.).is_empty());
    let vertices = clip(5.);
    assert!(!vertices.is_empty());
    let (mut near, mut far) = (f32::MAX, f32::MIN);
    for v in vertices {
        assert_eq!(v.normal, bevel.normal.to_array());
        let p = Vec3::from_array(v.pos) - Vec3::Z * DECAL_NORMAL_OFFSET;
        assert!((v.uv[0] - (0.5 + p.x / 32.)).abs() < 1e-5);
        assert!((v.proj_aux[2] - (0.5 + p.z / 10.)).abs() < 1e-5);
        near = near.min(p.z);
        far = far.max(p.z);
    }
    assert!((near + 7.).abs() < 1e-5 && (far - 3.).abs() < 1e-5);
}

#[test]
fn bvh_triangle_decal_clipping_never_overhangs_stair_risers() {
    // Construct a 2-step Inferno-like staircase:
    // - Upper tread: y = 16, x in [-20, 20], z in [-20, 0] (normal +Y)
    // - Vertical riser: z = 0, x in [-20, 20], y in [0, 16] (normal +Z)
    // - Lower tread: y = 0, x in [-20, 20], z in [0, 20] (normal +Y)
    let tris = vec![
        // Upper tread (+Y)
        CollisionTriangle::new(
            Vec3::new(-20.0, 16.0, -20.0),
            Vec3::new(-20.0, 16.0, 0.0),
            Vec3::new(20.0, 16.0, 0.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-20.0, 16.0, -20.0),
            Vec3::new(20.0, 16.0, 0.0),
            Vec3::new(20.0, 16.0, -20.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        // Vertical riser (+Z)
        CollisionTriangle::new(
            Vec3::new(-20.0, 0.0, 0.0),
            Vec3::new(20.0, 0.0, 0.0),
            Vec3::new(20.0, 16.0, 0.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-20.0, 0.0, 0.0),
            Vec3::new(20.0, 16.0, 0.0),
            Vec3::new(-20.0, 16.0, 0.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        // Lower tread (+Y)
        CollisionTriangle::new(
            Vec3::new(-20.0, 0.0, 0.0),
            Vec3::new(-20.0, 0.0, 20.0),
            Vec3::new(20.0, 0.0, 20.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-20.0, 0.0, 0.0),
            Vec3::new(20.0, 0.0, 20.0),
            Vec3::new(20.0, 0.0, 0.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
    ];
    let bvh = WorldCollisionBvh::from_triangles(tris);

    // Verify visit_triangles finds triangles overlapping the query AABB.
    let mut visited = 0usize;
    bvh.visit_triangles(
        Vec3::new(-10.0, 15.0, -15.0),
        Vec3::new(10.0, 17.0, 1.0),
        |_| visited += 1,
    );
    assert!(
        visited >= 2,
        "expected upper tread triangles to be visited, got {visited}"
    );

    // Project a large 60x60 blood decal right near the edge of the upper stair tread (z = -5).
    // Without triangle clipping it would overhang z = 0..+25 over the drop; with clipping every
    // vertex MUST stay within x in [-20, 20], z in [-20, 0], and y == 16.14 (NORMAL_OFFSET).
    let (verts, indices) = clip_decal_to_bvh(
        &bvh,
        Vec3::new(0.0, 16.0, -5.0),
        Vec3::Y,
        Vec3::X,
        30.0,
        30.0,
        false,
        [5.0, 0.96, 1.0, 0.55],
        [0.0, 0.0, 0.5, 1.0],
        None,
    );
    assert!(
        !indices.is_empty(),
        "clipped upper tread should emit triangles"
    );
    for v in &verts {
        assert!(
            (v.pos[1] - (16.0 + DECAL_NORMAL_OFFSET)).abs() < 1e-3,
            "vertex dropped off upper step: {:?}",
            v.pos
        );
        assert!(
            v.pos[2] <= 1e-3 && v.pos[2] >= -20.0 - 1e-3,
            "blood vertex overhung stair riser past z=0: {:?}",
            v.pos
        );
        assert!(
            v.pos[0] >= -20.0 - 1e-3 && v.pos[0] <= 20.0 + 1e-3,
            "blood vertex exceeded step width: {:?}",
            v.pos
        );
    }
}

#[test]
fn blood_coverage_threshold_aging_and_decal_sizing_match_baseline() {
    // Steady-state (> 10s, opacity >= 0.98) preserves the 0.86 threshold at density zero.
    assert_eq!(eval_blood_coverage(0.50, 15.0, 0.99, 0.0, 0.0), 0.0);
    assert_eq!(eval_blood_coverage(0.86, 15.0, 0.99, 0.0, 0.0), 0.0);
    let mid = eval_blood_coverage(0.94, 15.0, 0.99, 0.0, 0.0);
    assert!(
        (mid - 0.25).abs() < 1e-4,
        "expected (0.08*6.25)^2 = 0.25, got {mid}"
    );
    // At alpha = 1.0: ((1.0 - 0.86) * 6.25)^2 = 0.875^2 = 0.765625.
    let peak = eval_blood_coverage(1.0, 15.0, 0.99, 0.0, 0.0);
    assert!(
        (peak - 0.875_f32.powi(2)).abs() < 1e-4,
        "expected 0.875^2 = 0.765625, got {peak}"
    );

    // Fresh aging blood (< 0.15s) grows from the center (radial_dist = 0) before the outer rim.
    let center_early = eval_blood_coverage(0.92, 0.08, 0.96, 0.0, 0.0);
    let rim_early = eval_blood_coverage(0.92, 0.08, 0.96, 0.45, 0.0);
    assert!(
        center_early > rim_early,
        "fresh blood should spread outward from center: center={center_early} rim={rim_early}"
    );

    let spray = eval_blood_coverage(0.86, 15.0, 0.99, 0.0, 0.55);
    let overprint = eval_blood_coverage(0.86, 15.0, 0.99, 0.0, 1.0);
    assert!(overprint > spray && spray > 0.0);

    // Unloaded decal placeholder is neutral 1x1 transparent (`[128, 128, 128, 0]`).
    assert_eq!(PLACEHOLDER_DECAL_RGBA, [128, 128, 128, 0]);

    // Bullet hole sizes and molotov 15u grid cell deduplication.
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let bvh = sample_room_bvh();
    let mut decals = WorldDecalSystem::new_procedural(&gpu, 1);
    decals.set_decal_time(5.0);

    let wood_hit = decals
        .add_bullet_impact(
            &bvh,
            Vec3::new(0.0, 50.0, 20.0),
            Vec3::new(0.0, 50.0, -100.0),
            Some(SurfaceMaterialKind::Wood),
            1,
        )
        .expect("wood bullet");
    assert!(wood_hit.half_width >= 2.8 && wood_hit.half_width <= 3.7);
    assert!(wood_hit.half_height >= 1.55 && wood_hit.half_height <= 2.35);
    assert!((wood_hit.opacity - 0.88).abs() < 1e-4);

    let concrete_hit = decals
        .add_bullet_impact(
            &bvh,
            Vec3::new(10.0, 50.0, 20.0),
            Vec3::new(10.0, 50.0, -100.0),
            Some(SurfaceMaterialKind::Concrete),
            1,
        )
        .expect("concrete bullet");
    assert!((2.65..=3.15).contains(&concrete_hit.half_width));
    assert_eq!(concrete_hit.half_width, concrete_hit.half_height);

    // Per-cell Molotov burns deduplicate within the same 15u grid cell.
    let b1 = decals.add_molotov_burn_cell(&bvh, Vec3::new(3.0, 4.0, 2.0), 5.0, Some(12.0), 1);
    let b2 = decals.add_molotov_burn_cell(&bvh, Vec3::new(5.0, 4.0, 3.0), 5.0, Some(12.0), 2);
    let b3 = decals.add_molotov_burn_cell(&bvh, Vec3::new(30.0, 4.0, 2.0), 5.0, Some(12.0), 3);
    assert!(b1.is_some());
    assert!(b2.is_none(), "duplicate 15u grid cell should be skipped");
    assert!(b3.is_some());
    assert_eq!(decals.detailed_counts().3, 2);
}

#[test]
fn incremental_decal_emission_matches_round_rebuild_regardless_of_event_index() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let bvh = sample_room_bvh();
    let shots = [
        (Vec3::new(0.0, 50.0, 20.0), Vec3::new(0.0, 50.0, -100.0)),
        (Vec3::new(30.0, 40.0, 20.0), Vec3::new(30.0, 40.0, -100.0)),
        (Vec3::new(-20.0, 60.0, 20.0), Vec3::new(-25.0, 55.0, -100.0)),
    ];
    let emit = |decals: &mut WorldDecalSystem, first_index: u32| {
        for (index, &(start, end)) in (first_index..).zip(&shots) {
            decals.add_bullet_impact(&bvh, start, end, None, index);
            let victim = end + Vec3::new(0.0, 6.0, 30.0);
            decals.add_blood_splatter(&bvh, victim, Vec3::NEG_Z, 100.0, true, true, index);
        }
    };
    let mut rebuilt = WorldDecalSystem::new_procedural(&gpu, 1);
    rebuilt.begin_round_rebuild();
    emit(&mut rebuilt, 0);
    rebuilt.end_round_rebuild();
    let mut incremental = WorldDecalSystem::new_procedural(&gpu, 1);
    emit(&mut incremental, 1_000);

    let dump = |d: &WorldDecalSystem| {
        format!(
            "{:?}
{:?}",
            d.bullet_ring, d.blood_ring
        )
    };
    assert_eq!(rebuilt.bullet_ring.len(), shots.len());
    assert!(!rebuilt.blood_ring.is_empty());
    assert_eq!(dump(&rebuilt), dump(&incremental));
}

/// World decals fog every blend path toward its neutral value (alpha: fog colour, multiply: 1.0,
/// 2x modulate: 0.5) using the map's gradient fog.
#[test]
fn decals_apply_map_gradient_fog_on_every_blend_path() {
    assert_eq!(
        std::mem::size_of::<super::types::DecalFrameUniforms>(),
        64 + 16 * 9
    );
    let wgsl = include_str!("../shaders/decals.wgsl");
    assert!(wgsl.contains("let fog = eval_map_gradient_fog(in.world_pos, frame.eye_pos.xyz);"));
    assert!(wgsl.contains("return vec4<f32>(lit * fog.a + fog.rgb, coverage);"));
    assert!(wgsl.contains("return vec4<f32>(texel.rgb * fog.a + fog.rgb, alpha);"));
    assert!(wgsl.contains("mix(vec3<f32>(1.0), modulated_rgb, fog.a)"));
    assert!(wgsl.contains("mix(vec3<f32>(0.5), mix(vec3<f32>(0.5), texel.rgb, alpha), fog.a)"));
}
