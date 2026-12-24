use super::{types::SheetId, *};
use crate::{
    decals_gpu::{CollisionTriangle, SurfaceMaterialKind},
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

fn floor_bvh() -> WorldCollisionBvh {
    WorldCollisionBvh::from_triangles(vec![
        CollisionTriangle::new(
            Vec3::new(-500.0, 0.0, -500.0),
            Vec3::new(-500.0, 0.0, 500.0),
            Vec3::new(500.0, 0.0, 500.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-500.0, 0.0, -500.0),
            Vec3::new(500.0, 0.0, 500.0),
            Vec3::new(500.0, 0.0, -500.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
    ])
}

#[test]
fn cs2_tracers_follow_cadence_suppressors_and_flying_segment_math() {
    // Removable silencers use the recorded shot state. MP5-SD is always suppressed.
    assert!(!combat_shot_has_tracer(Some(60), true, Some(0), false));
    assert!(!combat_shot_has_tracer(Some(61), true, Some(0), false));
    assert!(combat_shot_has_tracer(Some(60), false, Some(0), false));
    assert!(!combat_shot_has_tracer(Some(60), false, Some(1), false));
    assert!(combat_shot_has_tracer(Some(61), false, Some(1), false));
    assert!(!combat_shot_has_tracer(Some(23), false, Some(0), false));
    assert!(!combat_shot_has_tracer(Some(7), true, Some(0), false));
    for item in [7, 17, 19, 24, 26, 33, 34] {
        for shot in 0..6 {
            assert!(combat_shot_has_tracer(Some(item), false, Some(shot), true));
        }
    }
    assert!(!combat_shot_has_tracer(Some(23), false, Some(1), true));
    assert!(!combat_shot_has_tracer(Some(60), true, Some(1), true));
    // m_nTracerFrequency in scripts/weapons.vdata_c is three for unsuppressed SMGs.
    for item in [17, 19, 24, 26, 33, 34] {
        for shot in 0..6 {
            assert_eq!(
                combat_shot_has_tracer(Some(item), false, Some(shot), false),
                shot % 3 == 0
            );
        }
    }
    // Automatic rifles (AK-47=7, M4A4=16) follow CS2's 1-in-3 cadence.
    assert!(combat_shot_has_tracer(Some(7), false, Some(0), false));
    assert!(!combat_shot_has_tracer(Some(7), false, Some(1), false));
    assert!(!combat_shot_has_tracer(Some(7), false, Some(2), false));
    assert!(combat_shot_has_tracer(Some(7), false, Some(3), false));
    // Snipers (AWP=9) and pistols (Deagle=1) show every shot.
    assert!(combat_shot_has_tracer(Some(9), false, Some(1), false));
    assert!(combat_shot_has_tracer(Some(1), false, Some(2), false));

    // Flying tracer streak moves from start toward end instead of spanning full static distance.
    let start = Vec3::new(0.0, 50.0, 0.0);
    let end = Vec3::new(0.0, 50.0, -1000.0);
    let shot = TracerInput {
        start_world: start,
        end_world: end,
        body_distance: None,
        pov: false,
        age_sec: 0.02,
        simulation_step_sec: 1. / 64.,
        weapon_item_def: Some(7),
        suppressed: false,
        shot_index: Some(0),
    };
    let sample =
        |age_sec| evaluate_tracer_segment(&TracerInput { age_sec, ..shot }, 0., None, false);
    let (tail_early, head_early, fade_early) = sample(0.020).expect("early tracer visible");
    let (tail_late, head_late, fade_late) = sample(0.054).expect("late tracer visible");
    assert!(head_early.z < tail_early.z, "head leads tail along -Z");
    assert!(
        head_late.z < head_early.z,
        "head advances toward target over time"
    );
    assert!(tail_late.z < tail_early.z, "tail follows behind head");
    assert!(
        (tail_late.distance(head_late) - 900.).abs() < 0.01,
        "streak respects max trail length"
    );
    assert!(fade_early > fade_late && fade_late > 0.0);
    assert!(sample(0.056).is_none());

    // End-to-end GPU batching into the sRGB trail and its atlas overlay.
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let frame = CombatFrameInput {
        round_index: 1,
        tick: 200.0,
        tick_rate: 64.0,
        tracers: vec![
            shot,
            TracerInput {
                weapon_item_def: Some(60), // M4A1-S suppressed: must be skipped
                suppressed: true,
                ..shot
            },
        ],
        ..Default::default()
    };
    fx.step(&frame, None);
    let eye = Vec3::new(120.0, 60.0, -300.0);
    let vp = crate::camera::perspective_rh(60_f32.to_radians(), 16.0 / 9.0, 4.0, 4000.0)
        * crate::camera::look_at_rh(eye, Vec3::new(0.0, 50.0, -400.0), Vec3::Y);
    fx.prepare(
        &gpu.device,
        &gpu.queue,
        &FxRenderParams {
            view_proj: vp,
            eye_pos: eye,
            camera_right: Vec3::Z,
            camera_up: Vec3::Y,
            sun_dir: Vec3::Y,
            sun_color: Vec3::ONE,
            sky_color: Vec3::splat(0.4),
            ground_color: Vec3::splat(0.2),
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            z_near: 4.0,
            z_far: 4000.0,
            viewport_width: 64,
            viewport_height: 64,
            time_sec: 1.0,
            soft_depth_enabled: false,
        },
        None,
    );
    let tracer_batch = fx
        .draw_batches
        .iter()
        .find(|b| b.additive && b.sheet_idx == SheetId::TracerTrail as usize)
        .expect("additive tracer batch present");
    assert_eq!(
        tracer_batch.index_count, 6,
        "only the unsuppressed shot emits an additive streak"
    );
    let layers = &fx.draw_batches[fx.tracer_batches.clone()];
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[0].sheet_idx, SheetId::ImpactSpark as usize);
    assert!(!layers[0].additive);
    assert_eq!(layers[0].index_count, 6);
    assert_eq!(layers[1].sheet_idx, SheetId::TracerTrail as usize);
    assert!(layers[1].additive);
    for batch in layers {
        let tail = fx.cpu_sprite_indices[batch.index_start as usize] as usize;
        assert!(fx.cpu_sprite_verts[tail].uv[1] < fx.cpu_sprite_verts[tail + 2].uv[1]);
    }
}

#[test]
fn combat_fx_60hz_casing_bounce_90hz_debris_c4_tempo_and_vulkan_render() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let bvh = floor_bvh();
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);

    // 1) Fire AK-47 + drop magazine + shatter glass window + plant C4 + fly smoke grenade!
    let mut frame = CombatFrameInput {
        round_index: 1,
        tick: 100.0,
        tick_rate: 64.0,
        fire_events: vec![FireEvent {
            age_sec: 0.0,
            newly_emitted: true,
            pov: None,
            weapon_item_def: Some(7),
            muzzle_pos_world: Vec3::new(0.0, 48.0, 0.0),
            muzzle_forward: Vec3::NEG_Z,
            muzzle_right: Vec3::X,
            muzzle_up: Vec3::Y,
            suppressed: false,
            seed: 7,
            eject: None,
        }],
        impact_events: vec![
            ImpactEvent {
                start_world: Vec3::new(0.0, 48.0, 0.0),
                end_world: Vec3::new(0.0, 10.0, -80.0),
                normal_world: Vec3::Z,
                material: SurfaceMaterialKind::Metal,
                seed: 13,
            },
            ImpactEvent {
                start_world: Vec3::new(0.0, 48.0, 0.0),
                end_world: Vec3::new(20.0, 2.0, -60.0),
                normal_world: Vec3::Y,
                material: SurfaceMaterialKind::Water,
                seed: 17,
            },
        ],
        hurt_events: vec![HurtEvent {
            victim_pos_world: Vec3::new(15.0, 58.0, -70.0),
            shot_dir_world: Vec3::NEG_Z,
            shot_distance: Some(96.),
            probe_tint: Vec3::ONE,
            age_sec: 0.0,
            damage: 92.0,
            helmet_dink: true,
            seed: 23,
        }],
        mag_drops: vec![MagDropEvent {
            position_world: Vec3::new(2.0, 40.0, 0.0),
            velocity_world: Vec3::new(12.0, -5.0, 8.0),
            weapon: "weapon_ak47".to_owned(),
            seed: 31,
        }],
        breakables: vec![BreakableEvent {
            prop_id: 9,
            position_world: Vec3::new(-20.0, 45.0, -50.0),
            half_extents: Vec3::new(12.0, 18.0, 2.0),
            material: SurfaceMaterialKind::Glass,
            seed: 41,
        }],
        flying_grenades: vec![FlyingGrenadeState {
            id: 500,
            kind: GrenadeKind::HeGrenade,
            position_world: Vec3::new(0.0, 70.0, -30.0),
            velocity_world: Vec3::new(40.0, 10.0, -120.0),
            team_ct: true,
            age_sec: 0.3,
        }],
        planted_c4: Some(PlantedC4State {
            position_world: Vec3::new(30.0, 0.0, -40.0),
            planted_age_sec: 1.02,
            timer_sec: 40.0,
            detonated_age_sec: None,
            defused: false,
        }),
        ..Default::default()
    };
    fx.step(&frame, Some(&bvh));

    assert!(
        !fx.dynamic_point_lights().is_empty(),
        "C4 LED should emit a point light"
    );
    assert_eq!(
        fx.casings_and_mags().len(),
        2,
        "1 ejected brass casing + 1 dropped mag"
    );
    assert_eq!(
        fx.debris_shards().len(),
        18,
        "18 glass shards from shattered window"
    );

    // 2) Step forward 1.2s in 64Hz increments and verify 60Hz casings/mags & 90Hz debris bounce above floor y=0!
    frame.fire_events.clear();
    frame.impact_events.clear();
    frame.hurt_events.clear();
    frame.mag_drops.clear();
    frame.breakables.clear();
    for step_i in 1..=76 {
        frame.tick = 100.0 + f64::from(step_i);
        frame.flying_grenades[0].position_world += Vec3::new(1.5, -0.2, -3.5);
        frame.flying_grenades[0].age_sec += 1.0 / 64.0;
        fx.step(&frame, Some(&bvh));
    }

    let any_bounced_casing = fx.casings_and_mags().iter().any(|b| b.bounces > 0);
    let any_bounced_debris = fx.debris_shards().iter().any(|d| d.bounces > 0);
    assert!(
        any_bounced_casing,
        "60Hz shell casing / mag should bounce off floor"
    );
    assert!(
        any_bounced_debris,
        "90Hz breakable debris should bounce off floor"
    );
    for b in fx.casings_and_mags() {
        assert!(b.pos.y >= -0.5, "casing penetrated floor: y={}", b.pos.y);
    }

    // 3) Verify C4 LED accelerates: pulse at t=1.02s is bright, later interval is shorter.
    assert!(c4_led_blink_pulse(1.02, 40.0) > 0.8);
    assert_eq!(c4_led_blink_pulse(39.5, 40.0), 0.0, "final second is quiet");

    // 4) Execute full Vulkan render pass for `fx_particles.wgsl` (sprites + 3D meshes).
    // The long bounce simulation above intentionally lets the original burst
    // expire. Emit one fresh impact so this pass exercises the read-only depth
    // sampling path with a live translucent sprite.
    frame.tick += 1.;
    frame.impact_events.push(ImpactEvent {
        start_world: Vec3::new(0.0, 48.0, 0.0),
        end_world: Vec3::new(0.0, 10.0, -80.0),
        normal_world: Vec3::Z,
        material: SurfaceMaterialKind::Metal,
        seed: 59,
    });
    fx.step(&frame, Some(&bvh));
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let actors = crate::actor_cosmetics_gpu::ActorPbrPipelines::new_uncompiled(&gpu, &shadow_bgl);
    let maps = crate::map_lighting_gpu::MapFullPipelines::new_uncompiled(&gpu, &shadow_bgl);
    let lighting = crate::map_lighting_gpu::upload_fallback_actor_lighting(&gpu, &maps);
    let shadows =
        crate::shadows_gpu::ShadowSystem::new(&gpu, &maps.depth_material_bgl, &actors.material_bgl);
    let (width, height) = (128u32, 128u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-fx-hdr"),
        size: wgpu::Extent3d {
            width,
            height,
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
        label: Some("test-fx-depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let eye = Vec3::new(0.0, 55.0, 110.0);
    let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 25.0, -50.0), Vec3::Y);
    let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 2.0, 2000.0);
    let params = FxRenderParams {
        view_proj: proj * view,
        eye_pos: eye,
        camera_right: Vec3::X,
        camera_up: Vec3::Y,
        sun_dir: Vec3::new(0.3, 0.8, 0.4).normalize(),
        sun_color: Vec3::splat(1.8),
        sky_color: Vec3::new(0.4, 0.55, 0.8),
        ground_color: Vec3::new(0.2, 0.18, 0.16),
        clip_plane: [0.0, -1.0, 0.0, 1e9],
        z_near: 2.0,
        z_far: 2000.0,
        viewport_width: width,
        viewport_height: height,
        time_sec: 1.5,
        soft_depth_enabled: true,
    };
    fx.prepare(
        &gpu.device,
        &gpu.queue,
        &params,
        // 1x engine path: sprites soft-depth sample the scene depth that Pass 3 attaches.
        Some(&depth_view),
    );

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-fx-enc"),
        });
    assert!(
        !fx.draw_batches.is_empty(),
        "sprites must sample the read-only scene depth"
    );
    // Mirrors the engine's 1x frame: depth-writing meshes in the opaque pass, then soft-depth
    // sprites in a pass that attaches the same depth read-only while sampling it.
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test-fx-opaque-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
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
        fx.render_opaque_meshes(&mut pass, &lighting.lighting_bg, shadows.bind_group());
    }
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test-fx-read-only-depth-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: None,
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        fx.render_translucent(&mut pass, false);
    }
    gpu.queue.submit(Some(enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let err = crate::gpu::pollster_block_on(scope.pop());
    assert!(
        err.is_none(),
        "read-only depth attachment + depth sampling hazard: {err:?}"
    );

    // 5) POV shooter fires route muzzle flash sprites into the first-person overlay.
    let pov_frame = CombatFrameInput {
        round_index: 1,
        tick: 178.0,
        tick_rate: 64.0,
        fire_events: vec![FireEvent {
            age_sec: 0.0,
            newly_emitted: true,
            pov: Some(ProjectedMuzzle {
                position: Vec3::new(0.0, 62.0, -24.0),
                axis: Vec3::NEG_Z,
                radius_scale: 1.0,
            }),
            weapon_item_def: Some(16),
            muzzle_pos_world: Vec3::new(0.0, 62.0, -24.0),
            muzzle_forward: Vec3::NEG_Z,
            muzzle_right: Vec3::X,
            muzzle_up: Vec3::Y,
            suppressed: false,
            seed: 99,
            eject: None,
        }],
        ..Default::default()
    };
    fx.step(&pov_frame, Some(&bvh));
    assert!(
        fx.dynamic_point_lights().is_empty(),
        "a shot with no native point-light data must not emit a surrogate light"
    );
    // One visible beam and three bloom-only renderers. The extra quads must
    // bypass both the world draw and the full-resolution POV colour pass.
    let layer = vibe_cs_source_assets::TrailBloomLayer {
        flame: false,
        head_color: [255.; 3],
        tail_color: [255., 165., 0.],
        tint: [255.; 3],
        overbright: 4.,
        radius_scale: 0.5,
        taper: 0.5,
        lighten: false,
    };
    fx.muzzle_flashes.push(ActiveParticle {
        sheet: SheetId::MuzzleBeam,
        pos: Vec3::new(1., 62., -24.),
        vel: Vec3::X * 100.,
        color: [1., 1., 1., 0.75],
        additive: true,
        pov_overlay: true,
        velocity_streak: 0.1,
        muzzle_trail: Some(types::MuzzleTrail {
            bloom_layers: Some(
                [
                    layer.clone(),
                    vibe_cs_source_assets::TrailBloomLayer {
                        flame: true,
                        lighten: true,
                        ..layer.clone()
                    },
                    vibe_cs_source_assets::TrailBloomLayer {
                        lighten: true,
                        radius_scale: 2.,
                        taper: 2.,
                        tint: [241., 194., 137.],
                        ..layer
                    },
                ]
                .into(),
            ),
            tail_color: [1.; 3],
            radius_taper: 3.,
            time: types::TrailTime::Ramp(0.),
            time_limits: [0., 1.],
            length_fade_in: 0.,
            max_size: None,
        }),
        ..Default::default()
    });
    fx.prepare(&gpu.device, &gpu.queue, &params, Some(&depth_view));
    let mut bloom = fx.muzzle_bloom[1]
        .iter()
        .filter(|b| b.sheet == SheetId::MuzzleBeam);
    let add = bloom.next().unwrap();
    let lighten = bloom.next().unwrap();
    assert!(bloom.next().is_none());
    assert!(!add.lighten && lighten.lighten);
    assert_eq!(add.indices.len(), 6);
    assert_eq!(lighten.indices.len(), 6);
    let flame = fx.muzzle_bloom[1]
        .iter()
        .find(|b| b.sheet == SheetId::MuzzleFlame && b.lighten)
        .unwrap();
    assert_eq!(flame.indices.len(), 6);
    assert_eq!(flame.indices.end, lighten.indices.start);
    assert!(!fx.has_world_bloom());
    let beam = fx
        .draw_batches
        .iter()
        .find(|b| b.pov_overlay && b.sheet_idx == SheetId::MuzzleBeam as usize)
        .unwrap();
    assert_eq!(beam.index_count, 6);
    let vertex = |index: u32| fx.cpu_sprite_verts[fx.cpu_sprite_indices[index as usize] as usize];
    for (range, tail_width, head_width) in [(&add.indices, 0.5, 1.), (&lighten.indices, 8., 4.)] {
        let pos = |i: u32| Vec3::from_array(vertex(range.start + i).pos);
        assert!((pos(0).distance(pos(1)) - tail_width).abs() < 1e-4);
        assert!((pos(2).distance(pos(5)) - head_width).abs() < 1e-4);
        assert_eq!(vertex(range.start).params[3], 4.);
        assert_eq!(vertex(range.start).params[0], -1.);
        assert_eq!(vertex(range.start).color[3], 0.75);
    }
    assert_eq!(vertex(add.indices.start + 2).color, [1., 1., 1., 0.75]);
    assert!(vertex(lighten.indices.start + 2).color[2] < 0.3);
    assert!(
        fx.has_pov_overlay(),
        "POV shot must emit a muzzle overlay batch"
    );
    let pov_scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pov_enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = pov_enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test-fx-pov-overlay-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        fx.render_pov_overlay(&mut pass);
        fx.render_muzzle_bloom(&gpu.device, &mut pass, Some(&depth_view));
    }
    gpu.queue.submit(Some(pov_enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let pov_err = crate::gpu::pollster_block_on(pov_scope.pop());
    assert!(
        pov_err.is_none(),
        "POV muzzle overlay validation error: {pov_err:?}"
    );

    // On a paused redraw only the live muzzle moves. No second shell,
    // smoke cloud or second set of flashes is created.
    let mut redraw = pov_frame;
    let count = fx.particles.len();
    let origin = fx.muzzle_flashes[0].pos;
    let radius = fx.muzzle_flashes[0].size_start;
    redraw.fire_events[0].newly_emitted = false;
    redraw.fire_events[0].pov.as_mut().unwrap().position += Vec3::X * 4.0;
    fx.step(&redraw, Some(&bvh));
    assert_eq!(fx.particles.len(), count);
    assert_eq!(fx.muzzle_flashes.len(), 3);
    assert_eq!(fx.muzzle_flashes[0].pos, origin + Vec3::X * 4.0);
    // With C_OP_RenderStandardLight metadata, light the true socket even
    // when the projected sprite has moved to match the world FOV.
    let projection = redraw.fire_events[0].pov.as_mut().unwrap();
    projection.radius_scale = 1.8;
    projection.axis = Vec3::X * 1.8;
    let eye = projection.position;
    fx.step(&redraw, Some(&bvh));
    let flash = &fx.muzzle_flashes[0];
    assert!((flash.size_start - radius * 1.8).abs() < 1e-6);
    assert!((flash.pos - eye - Vec3::X * (1.5 * 1.8)).length() < 1e-5);
    let socket = Vec3::new(7.0, 53.0, -20.0);
    redraw.fire_events[0].muzzle_pos_world = socket;
    fx.profiles.0.insert(
        "muzzleLight".into(),
        serde_json::from_value(serde_json::json!({
            "fade_out_absolute": false, "birth_times": [],
            "light_color": [226.0, 125.0, 37.0], "light_radius_scale": 0.5,
            "life": [0.05, 0.05], "radius": [160.0, 160.0]
        }))
        .unwrap(),
    );
    fx.step(&redraw, Some(&bvh));
    assert!(fx.dynamic_point_lights().is_empty(), "missing intensity");
    fx.profiles
        .0
        .get_mut("muzzleLight")
        .unwrap()
        .light_intensity = Some(0.2);
    fx.step(&redraw, Some(&bvh));
    let [light] = fx.dynamic_point_lights() else {
        panic!("expected one native light")
    };
    assert!(light.inverse_square);
    assert_eq!(light.center_world, socket);
    assert!((light.radius - 80.0).abs() < 1e-5);
    assert!((light.intensity - 0.2).abs() < 1e-5);
    // In capture mode the light grid follows the visible muzzle by one frame.
    redraw.capture_frame_sec = 1.0 / 60.0;
    for (frame, lit) in [(0, false), (1, true), (3, true), (4, false), (0, false)] {
        redraw.fire_events[0].age_sec = frame as f32 / 60.;
        fx.step(&redraw, Some(&bvh));
        assert_eq!(!fx.dynamic_point_lights().is_empty(), lit, "frame {frame}");
    }
    redraw.capture_frame_sec = 0.;
    redraw.fire_events[0].suppressed = true;
    fx.step(&redraw, Some(&bvh));
    assert!(fx.dynamic_point_lights().is_empty(), "suppressed fire");
    assert!(fx.muzzle_flashes.is_empty());
    let mut pistol_light = fx.profiles.get("muzzleLight").unwrap().clone();
    pistol_light.radius = Some([80.; 2]);
    pistol_light.light_intensity = Some(0.1);
    pistol_light.radius_scale = Some(1.75);
    pistol_light.pov_radius_scale = Some(1. / 1.75);
    fx.profiles
        .0
        .insert("muzzlePistolLight".into(), pistol_light);
    for (item, silenced, visible) in [
        (23, false, false),
        (60, true, false),
        (61, true, false),
        (60, false, true),
        (61, false, true),
    ] {
        redraw.fire_events[0].weapon_item_def = Some(item);
        redraw.fire_events[0].suppressed = silenced;
        fx.step(&redraw, Some(&bvh));
        assert_eq!(!fx.dynamic_point_lights().is_empty(), visible);
        assert_eq!(!fx.muzzle_flashes.is_empty(), visible);
        if item == 61 && visible {
            let light = &fx.dynamic_point_lights()[0];
            assert!((light.radius - 40.).abs() < 1e-5);
            assert_eq!(light.intensity, 0.1);
        }
    }
    // The SMG group selects primary, alternate and empty. Its light is independent.
    let mut light = fx.profiles.get("muzzleLight").unwrap().clone();
    light.life = Some([0.052; 2]);
    light.color = Some([[198., 131., 80.], [216., 216., 216.]]);
    fx.profiles.0.insert("muzzleSmgLight".into(), light);
    let mut steam = fx.sheets[SheetId::MuzzleFire as usize].sequences[0].clone();
    steam.frames[0].uncropped = [0.25, 0.125, 0.75, 0.625];
    fx.pipelines.steam_sequence = Some(steam);
    for id in ["muzzleSmg", "muzzleSmgAlternate"] {
        let side = if id == "muzzleSmgAlternate" { 1. } else { 0. };
        let lighten = id == "muzzleSmg";
        fx.profiles.0.insert(
            id.into(),
            serde_json::from_value(serde_json::json!({
                "birth_times": [0.], "max_particles": 6, "life": [0.05, 0.075],
                "min_sim_time": 0.0045, "max_sim_time": 0.025, "fade_out": [0.015, 0.015],
                "frame_remap": [0.55, 0.66], "frame_ramp": 10.,
                "growth": [1., 2., 0.5],
                "radius": [1., 1.], "radius_scale": 0.5, "pov_radius_scale": 0.5,
                "radius_curve": [[0., 4., 0., 0.], [1., 4., 0., 0.]],
                "alpha": [0.72, 0.72], "alpha_scale": 0.5, "fade_out_absolute": true,
                "pov_alpha2_scale": 0.5, "overbright": 2., "bloom_overbright": 2.,
                "color": [[255., 255., 255.], [255., 255., 255.]], "add_self": 1.,
                "muzzle_layer": (!lighten).then_some(vibe_cs_source_assets::MuzzleLayer::BloomSteam(1.)),
                "bloom_lighten": lighten,
                "collection_scale": [1., 1.],
                "offset": [[3., 0., 0.], [10., side, side]]
            }))
            .unwrap(),
        );
    }
    redraw.fire_events[0].weapon_item_def = Some(33);
    redraw.fire_events[0].newly_emitted = true;
    for seed in 1..=3 {
        redraw.tick += 5.;
        redraw.fire_events[0].seed = seed;
        fx.step(&redraw, Some(&bvh));
        if seed == 3 {
            assert!(fx.muzzle_flashes.is_empty());
        } else {
            assert_eq!(fx.muzzle_flashes.len(), 6);
            let flash = &fx.muzzle_flashes[0];
            let sequence = flash.seq_seed;
            assert_eq!(flash.sheet, SheetId::MuzzleFire);
            assert_eq!(flash.color[..3], [4.; 3]);
            assert!((flash.size_start - 1.8).abs() < 1e-6);
            assert!((flash.color[3] - 0.18).abs() < 1e-6);
            assert_eq!(flash.bloom_ratio, 2.);
            assert_eq!(flash.bloom_lighten, seed == 1);
            assert!((flash.pos - eye - Vec3::X * (3. * 1.8)).length() < 1e-5);
            let side = if seed == 2 { 0.5 } else { 0. };
            let expected = eye + Vec3::new(6.5 - side, side, 0.) * 1.8;
            assert!(fx.muzzle_flashes[3].pos.abs_diff_eq(expected, 1e-5));
            fx.prepare(&gpu.device, &gpu.queue, &params, Some(&depth_view));
            let batches: Vec<_> = fx.muzzle_bloom[1]
                .iter()
                .filter(|b| b.sheet == SheetId::MuzzleFire)
                .collect();
            assert_eq!(batches.len(), 1);
            assert_eq!(batches[0].lighten, seed == 1);
            assert_eq!(batches[0].indices.len(), 36);
            let first = fx.cpu_sprite_indices[batches[0].indices.start as usize] as usize;
            let vertex = fx.cpu_sprite_verts[first];
            if seed == 2 {
                assert_eq!(vertex.params[1..], [7., 1., 2.]);
                assert_eq!(vertex.uv, [0., 1.]);
                assert_eq!(vertex.card_uv, [0.25, 0.625]);
            } else {
                assert_eq!(vertex.params[1], 0.);
            }
            redraw.fire_events[0].newly_emitted = false;
            fx.step(&redraw, Some(&bvh));
            assert_eq!(fx.muzzle_flashes[0].seq_seed, sequence);
            redraw.fire_events[0].newly_emitted = true;
        }
        assert_eq!(fx.dynamic_point_lights().len(), 1);
    }
    redraw.fire_events[0].newly_emitted = false;
    let pov = redraw.fire_events[0].pov.take();
    redraw.fire_events[0].seed = 1;
    fx.step(&redraw, Some(&bvh));
    assert!((fx.muzzle_flashes[0].color[3] - 0.36).abs() < 1e-6);
    redraw.fire_events[0].pov = pov;
    // Each 52 ms light is visible on the next two 30 Hz frames, even
    // when a late first sample would leave under 33 ms of raw lifetime.
    redraw.capture_frame_sec = 1. / 30.;
    redraw.fire_events[0].seed = 1;
    let mut opening_tint = None;
    for phase in [0.03, 0.97] {
        for n in 0..=3 {
            redraw.fire_events[0].age_sec = (n as f32 + phase) / 30.;
            fx.step(&redraw, Some(&bvh));
            assert_eq!(!fx.dynamic_point_lights().is_empty(), matches!(n, 1 | 2));
            if let Some(light) = fx.dynamic_point_lights().first() {
                let [r, g, b] = light.color;
                assert!((0.42..0.54).contains(&r));
                assert!((0.046..0.15).contains(&g));
                assert!((0.001..0.011).contains(&b));
                assert_eq!(*opening_tint.get_or_insert(light.color), light.color);
            }
            if n <= 1 {
                assert_eq!(fx.muzzle_flashes.len(), 6);
                let flash = &fx.muzzle_flashes[0];
                let FlashExposure::Locked { step, .. } = flash.exposure else {
                    panic!()
                };
                assert_eq!(step, 0.025);
                assert!((flash.age - (n as f32 / 30. + 0.025)).abs() < 1e-6);
                let age = flash.animation_age();
                assert!((age - (0.0125 + n as f32 * 0.0045)).abs() < 1e-6);
                let socket = fx.muzzle_pose_age(
                    Some(33),
                    1,
                    redraw.fire_events[0].age_sec,
                    redraw.capture_frame_sec,
                );
                assert!((socket.unwrap() - n as f32 * 0.0045).abs() < 1e-6);
                let [initial, rate] = flash.manual_frame.unwrap();
                assert!(
                    initial + rate * age < 0.8,
                    "fire atlas reached its transparent tail"
                );
            } else if n == 3 {
                assert!(fx.muzzle_flashes.is_empty());
            }
        }
    }
    redraw.capture_frame_sec = 0.;
    redraw.fire_events[0].age_sec = 0.2;
    fx.step(&redraw, Some(&bvh));
    assert!(fx.dynamic_point_lights().is_empty(), "expired light");
    assert!(
        fx.muzzle_flashes.is_empty(),
        "expired burst must stay dark on seek"
    );

    // 6) Deterministic backward-seek guard resets transient FX cleanly.
    frame.tick = 50.0;
    fx.step(&frame, Some(&bvh));
    assert!(fx.casings_and_mags().is_empty());
    assert!(fx.debris_shards().is_empty());
}

#[test]
fn rigid_mesh_fade_scale_dissolves_mags_and_debris_instead_of_popping() {
    use super::render::{DEBRIS_FADE_WINDOW_SEC, MAG_FADE_WINDOW_SEC, mesh_fade_scale};
    // `fs_mesh` ignores alpha (opaque `blend: None`), so the fade must drive instance scale.
    // Round-persistent brass never fades (and must not turn NaN from `INFINITY - window`).
    assert!((mesh_fade_scale(f32::INFINITY, 0.0, MAG_FADE_WINDOW_SEC) - 1.0).abs() < 1e-6);
    assert!((mesh_fade_scale(f32::INFINITY, 1.0e6, MAG_FADE_WINDOW_SEC) - 1.0).abs() < 1e-6);
    assert!((mesh_fade_scale(6.5, f32::NAN, MAG_FADE_WINDOW_SEC) - 1.0).abs() < 1e-6);
    // Full size until the fade window, zero at end of life, partial inside the window.
    assert!((mesh_fade_scale(6.5, 1.0, MAG_FADE_WINDOW_SEC) - 1.0).abs() < 1e-6);
    assert!((mesh_fade_scale(6.5, 6.15, MAG_FADE_WINDOW_SEC) - 1.0).abs() < 1e-6);
    assert!(mesh_fade_scale(6.5, 6.5, MAG_FADE_WINDOW_SEC) <= 1e-6);
    let mid = mesh_fade_scale(3.0, 2.75, DEBRIS_FADE_WINDOW_SEC);
    assert!(mid > 0.2 && mid < 0.8, "mid-window debris scale {mid}");
    // Monotonic shrink across the whole window (no pop-in/pop-out).
    let mut prev = 1.0_f32;
    for i in 0..=32 {
        let age = 6.15 + MAG_FADE_WINDOW_SEC * i as f32 / 32.0;
        let s = mesh_fade_scale(6.5, age, MAG_FADE_WINDOW_SEC);
        assert!(
            (0.0..=1.0).contains(&s) && s <= prev + 1e-6,
            "age {age}: {s} > {prev}"
        );
        prev = s;
    }
    // Lifetimes shorter than the window start shrinking at spawn instead of underflowing.
    assert!(mesh_fade_scale(0.2, 0.1, DEBRIS_FADE_WINDOW_SEC) < 1.0);
}

#[test]
fn c4_led_and_cookie_quads_respect_sprite_buffer_capacity() {
    use super::render::sprite_quad_budget_left;
    use super::types::MAX_SPRITE_QUADS;
    assert!(sprite_quad_budget_left(0));
    assert!(sprite_quad_budget_left((MAX_SPRITE_QUADS - 1) * 6));
    assert!(!sprite_quad_budget_left(MAX_SPRITE_QUADS * 6));

    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    // Planted 1.05 s ago on a 40 s timer: inside the first LED beep, so both quads are emitted.
    fx.planted_c4 = Some(PlantedC4State {
        position_world: Vec3::new(10.0, 0.0, -20.0),
        planted_age_sec: 1.05,
        timer_sec: 40.0,
        detonated_age_sec: None,
        defused: false,
    });
    fx.append_c4_led_quad(Vec3::X, Vec3::Y);
    fx.append_c4_cookie_quad();
    assert_eq!(
        fx.cpu_sprite_indices.len(),
        12,
        "LED + cookie quads with free capacity"
    );

    // With the sprite VB/IB already full, neither quad may overflow `write_buffer`.
    fx.cpu_sprite_indices.clear();
    fx.cpu_sprite_indices.resize(MAX_SPRITE_QUADS * 6, 0);
    let verts_before = fx.cpu_sprite_verts.len();
    fx.append_c4_led_quad(Vec3::X, Vec3::Y);
    fx.append_c4_cookie_quad();
    assert_eq!(fx.cpu_sprite_indices.len(), MAX_SPRITE_QUADS * 6);
    assert_eq!(fx.cpu_sprite_verts.len(), verts_before);
}

#[test]
fn mesh_instance_upload_ranges_match_draw_order_and_clamp() {
    use super::render::mesh_instance_ranges;
    use super::types::MAX_MESH_INSTANCES;
    assert!(mesh_instance_ranges([3, 2, 5]).eq([(0, 3), (3, 2), (5, 5)]));
    assert!(mesh_instance_ranges([0, 0, 0]).eq([(0, 0), (0, 0), (0, 0)]));
    assert!(mesh_instance_ranges([2, 0, 3, 1, 5]).eq([(0, 2), (2, 0), (2, 3), (5, 1), (6, 5)]));
    // Overflow: casings fill first, mags get the remainder, debris is dropped (never past the buffer).
    let r: Vec<_> = mesh_instance_ranges([160, MAX_MESH_INSTANCES, 100]).collect();
    assert_eq!(
        r,
        [
            (0, 160),
            (160, MAX_MESH_INSTANCES - 160),
            (MAX_MESH_INSTANCES, 0)
        ]
    );
    assert!(r.iter().all(|&(first, n)| first + n <= MAX_MESH_INSTANCES));
}

/// Combat FX sprites/meshes apply the map's gradient fog (copied from `map_full.wgsl::eval_map_fog`):
/// lit media get in-scatter, emissive sprites only transmittance; uniform layout stays vec4-aligned.
#[test]
fn fx_particles_apply_map_gradient_fog_and_scene_lighting() {
    use super::pipeline::FxFrameUniforms;
    assert_eq!(std::mem::size_of::<FxFrameUniforms>() % 16, 0);
    assert_eq!(std::mem::size_of::<FxFrameUniforms>(), 64 + 16 * 10);
    let wgsl = include_str!("../shaders/fx_particles.wgsl");
    let map = include_str!("../shaders/map_full.wgsl");
    for line in [
        "let t = clamp(lighting.grad_fog.x + lighting.grad_fog.y * dist, 0.0, 1.0);",
        "let altitude = world_pos.y * world_scale + lighting.grad_fog_color.w;",
    ] {
        assert!(map.contains(line), "map fog drifted: {line}");
        assert!(
            wgsl.contains(
                &line
                    .replace("lighting.grad_fog_color", "frame.fog_color")
                    .replace("lighting.grad_fog", "frame.fog_grad")
            )
        );
    }
    assert!(wgsl.contains("return vec4<f32>(final_rgb * fog.a + fog.rgb * lit_factor, final_a);"));
    let mesh = super::pipeline::mesh_shader_source();
    assert!(mesh.contains("return vec4<f32>(lit * fog.a + fog.rgb, 1.0);"));
    assert!(mesh.contains("eval_prop_fog(in.world_pos, frame.eye_pos.xyz)"));
    assert!(mesh.contains("prop_reflection(in.world_pos, n, v, roughness, probe.rgb, brdf)"));
    assert!(mesh.contains("evaluate_map_actor_probe(in.world_pos, n)"));
    assert!(!wgsl.contains("* 0.72 + frame.sun_color.rgb * 0.35"));
}

#[test]
fn pov_muzzle_bloom_adds_flash_over_lighten_and_keeps_faint_beams() {
    use crate::gpu::test_textures::{read_texture, texture};
    use wgpu::{LoadOp, Operations, StoreOp, TextureUsages as Usage};

    let gpu = GpuContext::new(None).unwrap();
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    for (id, alpha) in [(SheetId::MuzzleFire, 255), (SheetId::MuzzleBeam, 51)] {
        let view = sprite_sheet::make_soft_radial_texture(&gpu.device, &gpu.queue, 1);
        gpu.queue.write_texture(
            view.texture().as_image_copy(),
            &[255, 255, 255, alpha],
            wgpu::TexelCopyBufferLayout::default(),
            view.texture().size(),
        );
        fx.sheets[id as usize] = GpuSpriteSheet::single_frame(
            &gpu,
            &fx.pipelines.sheet_bgl,
            Some(view),
            None,
            "muzzle sample",
        );
    }

    // Independent additive fire card, shared by both test channels.
    fx.muzzle_flashes.push(ActiveParticle {
        pos: Vec3::Z * 0.5,
        color: [0.75, 0., 0.75, 1.],
        sheet: SheetId::MuzzleFire,
        additive: true,
        pov_overlay: true,
        bloom_ratio: 1.,
        ..Default::default()
    });
    // A late Glock beam has vertex alpha 2/255. At texture alpha 51/255
    // its opacity falls below 0.002 but it still contributes to bloom.
    let trail = ActiveParticle {
        pos: Vec3::new(1., 0., 0.5),
        vel: Vec3::X * 20.,
        color: [0., 1., 0., 2. / 255.],
        sheet: SheetId::MuzzleBeam,
        additive: true,
        pov_overlay: true,
        velocity_streak: 0.1,
        bloom_ratio: 4.,
        muzzle_trail: Some(types::MuzzleTrail {
            bloom_layers: None,
            tail_color: [0., 1., 0.],
            radius_taper: 0.5,
            time: types::TrailTime::Ramp(0.),
            time_limits: [0., 1.],
            length_fade_in: 0.,
            max_size: None,
        }),
        ..Default::default()
    };
    // Red is one mixed trail. Blue is an independent MAX trail whose
    // contribution must not be added to the brighter fire card.
    let layer = |tint, lighten, overbright| vibe_cs_source_assets::TrailBloomLayer {
        flame: false,
        head_color: [255.; 3],
        tail_color: [255.; 3],
        tint,
        overbright,
        radius_scale: 1.,
        taper: 1.,
        lighten,
    };
    let red = [255., 0., 0.];
    for layers in [
        vec![layer([0., 0., 255.], true, 2.5)],
        vec![
            layer(red, true, 1.25),
            layer(red, true, 2.5),
            layer(red, false, 1.25),
        ],
    ] {
        let mut beam = trail.clone();
        beam.color[3] = 1.;
        beam.bloom_ratio = 0.;
        beam.muzzle_trail.as_mut().unwrap().bloom_layers = Some(layers.into());
        fx.muzzle_flashes.push(beam);
    }
    fx.muzzle_flashes.push(trail);

    let color = texture(
        &gpu,
        "muzzle bloom",
        [32, 32],
        1,
        HDR_FORMAT,
        Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
    )
    .create_view(&wgpu::TextureViewDescriptor::default());
    let depth = texture(
        &gpu,
        "muzzle depth",
        [128, 128],
        1,
        DEPTH_FORMAT,
        Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING,
    )
    .create_view(&wgpu::TextureViewDescriptor::default());
    let params = FxRenderParams {
        view_proj: glam::Mat4::IDENTITY,
        eye_pos: Vec3::ZERO,
        camera_right: Vec3::X,
        camera_up: Vec3::Y,
        sun_dir: Vec3::Y,
        sun_color: Vec3::ONE,
        sky_color: Vec3::ONE,
        ground_color: Vec3::ZERO,
        clip_plane: [0., -1., 0., 1e9],
        z_near: 2.,
        z_far: 2000.,
        viewport_width: 128,
        viewport_height: 128,
        time_sec: 0.,
        soft_depth_enabled: true,
    };
    fx.prepare(&gpu.device, &gpu.queue, &params, Some(&depth));
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &depth,
            depth_ops: Some(Operations {
                load: LoadOp::Clear(1.),
                store: StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color,
                resolve_target: None,
                depth_slice: None,
                ops: Operations {
                    load: LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        fx.render_muzzle_bloom(&gpu.device, &mut pass, Some(&depth));
    }
    gpu.queue.submit(Some(enc.finish()));
    let [r, g, b, _] = read_texture::<[u16; 4]>(&gpu, color.texture())[16 * 32 + 16];
    // Binary16: max(0.25, 0.5) + 0.25 + 0.75, 4 * 2/255 * 51/255, max(0.75, 0.5).
    assert!(
        r.abs_diff(0x3e00) <= 1 && g.abs_diff(0x1e6d) <= 1 && b == 0x3a00,
        "muzzle bloom RGB = [{r:04x}, {g:04x}, {b:04x}]"
    );
}

#[test]
fn opaque_meshes_validate_with_shared_prop_lighting() {
    use wgpu::naga;
    let source = super::pipeline::mesh_shader_source();
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|err| panic!("{}", err.emit_to_string(&source)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|err| panic!("{err:?}"));
}

#[test]
fn particle_curve_uses_hermite_tangents_in_time_units_and_clamps_endpoints() {
    use super::geometry::particle_curve;
    let knots = [[0.25, 1., 0., 8.], [0.75, 3., 0., 0.]];
    assert_eq!(particle_curve(&knots, 0.), 1.);
    assert_eq!(particle_curve(&knots, 0.5), 2.5);
    assert_eq!(particle_curve(&knots, 0.75), 3.);
    assert_eq!(particle_curve(&knots, 1.), 3.);
}
