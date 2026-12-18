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
    // Suppressed weapons (M4A1-S=60, USP-S=61, MP5-SD=23, or silenced flag) emit no tracers.
    assert!(!combat_shot_has_tracer(Some(60), false, Some(0)));
    assert!(!combat_shot_has_tracer(Some(61), false, Some(0)));
    assert!(!combat_shot_has_tracer(Some(7), true, Some(0)));
    // Automatic rifles (AK-47=7, M4A4=16) follow CS2's 1-in-3 cadence.
    assert!(combat_shot_has_tracer(Some(7), false, Some(0)));
    assert!(!combat_shot_has_tracer(Some(7), false, Some(1)));
    assert!(!combat_shot_has_tracer(Some(7), false, Some(2)));
    assert!(combat_shot_has_tracer(Some(7), false, Some(3)));
    // Snipers (AWP=9) and pistols (Deagle=1) show every shot.
    assert!(combat_shot_has_tracer(Some(9), false, Some(1)));
    assert!(combat_shot_has_tracer(Some(1), false, Some(2)));

    // Flying tracer streak moves from start toward end instead of spanning full static distance.
    let start = Vec3::new(0.0, 50.0, 0.0);
    let end = Vec3::new(0.0, 50.0, -1000.0);
    let (tail_early, head_early, fade_early) =
        evaluate_tracer_segment(start, end, 0.015, 18_000.0, Some(0.02), Some(360.0))
            .expect("early tracer visible");
    let (tail_late, head_late, fade_late) =
        evaluate_tracer_segment(start, end, 0.075, 18_000.0, Some(0.02), Some(360.0))
            .expect("late tracer visible");
    assert!(head_early.z < tail_early.z, "head leads tail along -Z");
    assert!(
        head_late.z < head_early.z,
        "head advances toward target over time"
    );
    assert!(tail_late.z < tail_early.z, "tail follows behind head");
    assert!(
        tail_early.distance(head_early) <= 360.5,
        "streak respects max trail length"
    );
    assert!(fade_early > fade_late && fade_late > 0.0);
    assert!(evaluate_tracer_segment(start, end, 0.12, 18_000.0, None, None).is_none());

    // End-to-end GPU batching into additive `SheetId::Tracer`.
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let frame = CombatFrameInput {
        round_index: 1,
        tick: 200.0,
        tick_rate: 64.0,
        tracers: vec![
            TracerInput {
                start_world: start,
                end_world: end,
                age_sec: 0.02,
                weapon_item_def: Some(7),
                suppressed: false,
                shot_index: Some(0),
            },
            TracerInput {
                start_world: start,
                end_world: end,
                age_sec: 0.02,
                weapon_item_def: Some(60), // M4A1-S suppressed: must be skipped
                suppressed: true,
                shot_index: Some(0),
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
        .find(|b| b.additive && b.sheet_idx == SheetId::Tracer as usize)
        .expect("additive tracer batch present");
    assert_eq!(
        tracer_batch.index_count, 6,
        "exactly one visible tracer quad emitted"
    );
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
            weapon: "weapon_ak47".to_owned(),
            muzzle_pos_world: Vec3::new(0.0, 48.0, 0.0),
            muzzle_forward: Vec3::NEG_Z,
            muzzle_right: Vec3::X,
            muzzle_up: Vec3::Y,
            suppressed: false,
            is_sniper: false,
            is_pistol: false,
            is_bolt_action: false,
            seed: 7,
            eject_attachment_world: None,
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
            damage: 92.0,
            headshot: true,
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
    let (w, h) = (128u32, 128u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-fx-hdr"),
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
        label: Some("test-fx-depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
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
        viewport_width: w,
        viewport_height: h,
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
        fx.render_opaque_meshes(&mut pass);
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
        fx.render_translucent(&mut pass);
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
            weapon: "weapon_m4a1".to_owned(),
            muzzle_pos_world: Vec3::new(0.0, 62.0, -24.0),
            muzzle_forward: Vec3::NEG_Z,
            muzzle_right: Vec3::X,
            muzzle_up: Vec3::Y,
            suppressed: false,
            is_sniper: false,
            is_pistol: false,
            is_bolt_action: false,
            seed: 99,
            eject_attachment_world: None,
        }],
        ..Default::default()
    };
    fx.step(&pov_frame, Some(&bvh));
    assert!(
        fx.dynamic_point_lights().is_empty(),
        "a shot with no native point-light data must not emit a surrogate light"
    );
    fx.prepare(&gpu.device, &gpu.queue, &params, Some(&depth_view));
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
    redraw.light_delay_sec = 1.0 / 60.0;
    for (frame, lit) in [(0, false), (1, true), (3, true), (4, false), (0, false)] {
        redraw.fire_events[0].age_sec = frame as f32 / 60.;
        fx.step(&redraw, Some(&bvh));
        assert_eq!(!fx.dynamic_point_lights().is_empty(), lit, "frame {frame}");
    }
    redraw.light_delay_sec = 0.;
    redraw.fire_events[0].suppressed = true;
    fx.step(&redraw, Some(&bvh));
    assert!(fx.dynamic_point_lights().is_empty(), "suppressed fire");
    redraw.fire_events[0].suppressed = false;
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
    assert_eq!(mesh_instance_ranges([3, 2, 5]), [(0, 3), (3, 2), (5, 5)]);
    assert_eq!(mesh_instance_ranges([0, 0, 0]), [(0, 0), (0, 0), (0, 0)]);
    // Overflow: casings fill first, mags get the remainder, debris is dropped (never past the buffer).
    let r = mesh_instance_ranges([160, MAX_MESH_INSTANCES, 100]);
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
    assert!(wgsl.contains("return vec4<f32>(lit * fog.a + fog.rgb, 1.0);"));
    assert!(!wgsl.contains("* 0.72 + frame.sun_color.rgb * 0.35"));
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
