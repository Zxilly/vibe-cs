//! HE blast sub-emitters must follow `explosion_hegrenade_brief_*` `.vpcf_c` authored ranges.

use glam::Vec3;

use super::{
    CombatFxSystem,
    he_blast::{
        HE_DEBRIS_CHUNKS, HE_SHOCKWAVE_DOME_RADIUS, blasts_vpcf, debris_vpcf, embers_vpcf,
        ground_vpcf,
    },
    types::{CombatFrameInput, HurtEvent, SheetId},
};
use crate::gpu::GpuContext;

fn he(age_sec: f32) -> super::types::GrenadeDetonateEvent {
    super::types::GrenadeDetonateEvent {
        kind: super::types::GrenadeKind::HeGrenade,
        age_sec,
        seed: 0x17BA,
        position_world: Vec3::new(0., -10., -500.),
        team_ct: false,
    }
}

#[test]
fn grenade_burst_starts_at_its_tick_and_seeks_to_the_same_motion() {
    let gpu = GpuContext::new(None).unwrap();
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let mut input = CombatFrameInput {
        tick: 99.,
        tick_rate: 64.,
        capture_frame_sec: 1. / 30.,
        ..Default::default()
    };
    fx.step(&input, None);
    input.tick = 101.;
    input.grenade_detonates.push(he(1. / 64.));
    fx.step(&input, None);
    let lens = fx
        .particles
        .iter()
        .find(|p| p.sheet == SheetId::HeLens)
        .unwrap();
    assert!((lens.age - 1. / 64.).abs() < 1e-6);
    assert_eq!(
        lens.pos,
        he(0.).position_world + super::types::HE_LENS_OFFSET
    );
    assert_ne!(fx.point_lights, []);

    input.grenade_detonates.clear();
    for tick in [103., 105., 107., 109.] {
        input.tick = tick;
        fx.step(&input, None);
    }
    let particles = fx.particles.clone();
    let shards = fx.debris_shards.clone();
    assert!(!shards.is_empty());
    assert!(!particles.is_empty());
    fx.reset();
    input.grenade_detonates.push(he(9. / 64.));
    fx.step(&input, None);
    assert_eq!(fx.point_lights, []);
    assert!(fx.particles.iter().all(|p| p.sheet != SheetId::HeLens));
    assert_eq!(particles.len(), fx.particles.len());
    for (a, b) in particles.iter().zip(&fx.particles) {
        assert_eq!(a.sheet, b.sheet);
        assert!(
            a.pos.distance(b.pos) < 0.002,
            "{:?} {:?} != {:?}",
            a.sheet,
            a.pos,
            b.pos
        );
        assert!(a.vel.distance(b.vel) < 0.002);
    }
    assert_eq!(shards.len(), fx.debris_shards.len());
    for (a, b) in shards.iter().zip(&fx.debris_shards) {
        assert_eq!(a.pos, b.pos);
        assert_eq!(a.rot, b.rot);
    }
}

#[test]
fn he_lens_draws_only_with_an_exposed_source() {
    let gpu = GpuContext::new(None).unwrap();
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    fx.spawn_grenade_detonate_fx(&he(0.));
    fx.particles.retain(|p| p.sheet == SheetId::HeLens);
    let mut visible = |z| {
        render_translucent(&gpu, &mut fx, z)
            .iter()
            .any(|pixel| pixel[0] > 0)
    };
    assert!(visible(1.), "the blast has a clear line of sight");
    assert!(!visible(0.5), "a foreground surface covers the blast");
}

#[test]
fn mist_uses_independent_linear_motion_tiles_and_signed_scales() {
    use crate::smoke_gpu::f16_to_f32;
    use vibe_cs_source_assets::{
        Encoding, MotionScale, NativeMip, NativeSpriteFrame, NativeSpriteMotion,
        NativeSpriteSequence, NativeSpriteSheet, NativeTexture,
    };
    let gpu = GpuContext::new(None).unwrap();
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let sheet = |tiles: [[f32; 4]; 2], pixel: fn(usize, usize) -> [u8; 4]| NativeSpriteSheet {
        texture: NativeTexture {
            linear: false,
            encoding: Encoding::Rgba8,
            mips: vec![NativeMip {
                width: 32,
                height: 32,
                data: (0..1024).flat_map(|i| pixel(i % 32, i / 32)).collect(),
            }],
        },
        sequences: vec![NativeSpriteSequence {
            id: 7,
            clamp: true,
            total_time: 2.,
            frames: tiles
                .into_iter()
                .map(|uv| NativeSpriteFrame {
                    duration: 1.,
                    cropped: uv,
                    uncropped: uv,
                })
                .collect(),
        }],
    };
    // The color tiles are horizontal. Both center samples are black. At a
    // half-frame the G/A field must move them right/down and right/up.
    let base = sheet([[0., 0., 0.5, 1.], [0.5, 0., 1., 1.]], |x, y| {
        match (x, y) {
            (10..=13, 22..=25) => [255, 0, 0, 255],
            (26..=29, 6..=9) => [0, 0, 255, 255],
            _ => [0, 0, 0, 255],
        }
    });
    let mut motion = NativeSpriteMotion {
        sheet: sheet([[0., 0., 1., 0.5], [0., 0.5, 1., 1.]], |_, y| {
            [0, if y < 16 { 191 } else { 64 }, 0, 255]
        }),
        uv_scale: [-0.5, -0.5],
    };
    motion.sheet.texture.linear = true;
    let id = SheetId::MuzzleAlternate;
    fx.sheets[id as usize] = super::GpuSpriteSheet::with_motion(
        &gpu,
        &fx.pipelines.sheet_bgl,
        &base,
        &motion,
        "test-mist",
    );
    fx.particles.push(super::ActiveParticle {
        pos: -10. * Vec3::Z,
        size_start: 5.,
        size_end: 5.,
        mode: super::blood::BLOOD_MIST_MODE,
        sheet: id,
        manual_frame: Some([0.25, 0.]),
        ..Default::default()
    });
    let mut center = |scale| {
        fx.particles[0].motion_scale = scale;
        let pixels = render_translucent(&gpu, &mut fx, 1.);
        let [r, g, b, _] = pixels[32 * 64 + 32].map(f16_to_f32);
        [r, g, b]
    };
    assert_eq!(center(None), [0.; 3]);
    // A 0.5 blend is 32768/65535 after vertex packing. The red channel
    // can round down one binary16 step when the HDR attachment is written.
    let blended = center(Some(MotionScale::Texture));
    assert!(Vec3::from_array(blended).abs_diff_eq(Vec3::new(0.5, 0., 0.5), 1. / 4096.));
    assert_eq!(center(Some(MotionScale::Texels([-16.; 2]))), blended);
    assert_eq!(center(Some(MotionScale::Texels([16.; 2]))), [0.; 3]);
}

fn render_translucent(gpu: &GpuContext, fx: &mut CombatFxSystem, z: f32) -> Vec<[u16; 4]> {
    use crate::{
        gpu::test_textures::{read_texture, texture},
        pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    };
    use wgpu::{LoadOp, Operations, StoreOp, TextureUsages as Usage};

    let color = texture(
        gpu,
        "sprite HDR",
        [64, 64],
        1,
        HDR_FORMAT,
        Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
    );
    let depth = texture(
        gpu,
        "sprite depth",
        [64, 64],
        1,
        DEPTH_FORMAT,
        Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING,
    );
    let color = color.create_view(&wgpu::TextureViewDescriptor::default());
    let depth = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let params = super::types::FxRenderParams {
        view_proj: crate::camera::perspective_rh(60_f32.to_radians(), 1., 2., 2000.),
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
        viewport_width: 64,
        viewport_height: 64,
        time_sec: 0.,
        soft_depth_enabled: true,
    };
    fx.prepare(&gpu.device, &gpu.queue, &params, Some(&depth));
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let attachment = |depth_ops| wgpu::RenderPassDepthStencilAttachment {
        view: &depth,
        depth_ops,
        stencil_ops: None,
    };
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        depth_stencil_attachment: Some(attachment(Some(Operations {
            load: LoadOp::Clear(z),
            store: StoreOp::Store,
        }))),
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
            depth_stencil_attachment: Some(attachment(None)),
            ..Default::default()
        });
        fx.render_translucent(&mut pass, false);
    }
    gpu.queue.submit(Some(enc.finish()));
    read_texture::<[u16; 4]>(gpu, color.texture())
}

fn within(range: [f32; 2], v: f32) -> bool {
    (range[0] - 1e-3..=range[1] + 1e-3).contains(&v)
}

#[test]
fn he_blast_follows_vpcf_brief_debris_and_smoke_ground() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let shards_before = fx.debris_shards.len();
    let particles_before = fx.particles.len();
    fx.spawn_he_debris_and_shockwave(Vec3::ZERO, 0xBEEF);

    let shards = &fx.debris_shards[shards_before..];
    assert_eq!(shards.len(), HE_DEBRIS_CHUNKS as usize);
    let [vmin, vmax] = debris_vpcf::VELOCITY;
    for shard in shards {
        // Authored `m_Gravity` z=-500 drives the rigid shard, and life covers the ballistic arc.
        assert!((shard.gravity + debris_vpcf::GRAVITY_Z).abs() < 1e-3);
        let flight = 2.0 * shard.vel.y.max(0.0) / shard.gravity;
        assert!(within(
            [debris_vpcf::LIFE[0] + flight, debris_vpcf::LIFE[1] + flight],
            shard.life
        ));
        assert!(within(debris_vpcf::RADIUS, shard.scale.x));
        // Source Z-up `C_INIT_VelocityRandom` → renderer Y-up.
        assert!(within([vmin[0], vmax[0]], shard.vel.x));
        assert!(within([vmin[2], vmax[2]], shard.vel.y));
        assert!(within([vmin[1], vmax[1]], shard.vel.z));
    }

    let ground: Vec<_> = fx.particles[particles_before..]
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::HeSmoke) && p.ground_aligned)
        .collect();
    assert_eq!(ground.len(), ground_vpcf::COUNT as usize);
    for puff in ground {
        assert!(within(ground_vpcf::LIFE, puff.life));
        assert!(within(ground_vpcf::ALPHA, puff.color[3]));
        assert!(within(ground_vpcf::SPEED, puff.vel.length()));
        assert!(puff.size_end <= HE_SHOCKWAVE_DOME_RADIUS * ground_vpcf::GROWTH[1] + 1e-3);
        assert!(puff.size_start < puff.size_end);
    }
}

#[test]
fn he_blast_spawns_vpcf_brief_embers_and_smoke_blasts() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let before = fx.particles.len();
    fx.spawn_he_debris_and_shockwave(Vec3::ZERO, 0x5EED);
    let spawned = &fx.particles[before..];

    let embers: Vec<_> = spawned
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::Tracer))
        .collect();
    assert_eq!(embers.len(), embers_vpcf::COUNT as usize);
    for e in embers {
        assert!(within(embers_vpcf::LIFE, e.life));
        assert!(within(embers_vpcf::ALPHA, e.color[3]));
        assert!(within([500.0, 2500.0], e.vel.length()));
        assert!((e.gravity + embers_vpcf::GRAVITY_Z).abs() < 1e-3);
        assert!(within(embers_vpcf::TRAIL_TIME, e.velocity_streak));
        assert!(e.additive && e.size_end <= e.size_start);
    }

    let blasts: Vec<_> = spawned
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::HeSmoke) && !p.ground_aligned)
        .collect();
    assert_eq!(blasts.len(), blasts_vpcf::COUNT as usize);
    for b in blasts {
        assert!(within(blasts_vpcf::LIFE, b.life));
        assert!(within(
            [blasts_vpcf::VELOCITY[0][2], blasts_vpcf::VELOCITY[1][2]],
            b.vel.y
        ));
        assert!(within(
            [
                blasts_vpcf::RADIUS[0] * blasts_vpcf::GROWTH[0],
                blasts_vpcf::RADIUS[1] * blasts_vpcf::GROWTH[0]
            ],
            b.size_start
        ));
        // `m_vecColorScale` 64/255 darkens the 223 grey smoke.
        assert!(b.color[0] < 0.1);
    }
}

#[test]
fn hurt_blood_has_anchored_trails_and_seek_stable_mist_and_spray() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let hit = HurtEvent {
        victim_pos_world: Vec3::ZERO,
        shot_dir_world: Vec3::X,
        shot_distance: Some(256.),
        probe_tint: Vec3::ONE,
        age_sec: 0.0,
        damage: 27.0,
        helmet_dink: false,
        seed: 0xB10D,
    };
    for (id, amount) in [("bloodTrailMed", 2), ("bloodAwayMed", 1)] {
        fx.profiles.0.insert(
            id.into(),
            serde_json::from_value(serde_json::json!({
                "birth_times": [0.], "max_particles": 3, "high_detail_burst": amount,
                "fade_out_absolute": false,
                "radius": [14., 20.], "growth": [0.25, 2., 0.5], "life": [0.5, 0.75],
                "velocity": [[120., 0., 0.], [250., 0., 0.]], "gravity": [0., 0., -450.],
                "drag": 0.05, "age_noise": [0.1, 0.125],
            }))
            .unwrap(),
        );
    }
    fx.spawn_hurt_fx(&HurtEvent {
        age_sec: 0.125,
        ..hit
    });
    let particles = &fx.sampled_particles;
    let trails: Vec<_> = particles
        .iter()
        .filter(|p| p.ribbon_tail.is_some())
        .collect();
    assert_eq!(trails.len(), 3);
    assert_eq!(
        trails
            .iter()
            .filter(|p| p.sheet == SheetId::BloodTrailMed)
            .count(),
        2
    );
    for p in trails {
        let tail = p.ribbon_tail.unwrap();
        assert!(p.pos.x > tail.x + 5.);
        assert!(tail.y < hit.victim_pos_world.y);
        assert!((p.gravity - 450.).abs() < 1e-3);
        assert!(p.source_alpha_zero > 0.2 && p.source_alpha_zero < 0.35);
    }
    let mut sample = |tick: f64| {
        let frame = CombatFrameInput {
            tick,
            tick_rate: 64.,
            hurt_events: vec![HurtEvent {
                age_sec: ((tick - 100.) / 64.) as f32,
                ..hit
            }],
            ..Default::default()
        };
        fx.step(&frame, None);
        fx.sampled_particles
            .iter()
            .map(|p| (p.sheet, p.pos, p.size_start, p.manual_frame))
            .collect::<Vec<_>>()
    };
    let first = sample(102.);
    assert_eq!(first.iter().filter(|p| p.0 == SheetId::BloodTop).count(), 3);
    let cores: Vec<_> = first.iter().filter(|p| p.0 == SheetId::BloodCore).collect();
    assert_eq!(cores.len(), 3);
    for (spray, core) in first.iter().filter(|p| p.0 == SheetId::BloodTop).zip(cores) {
        assert_eq!(spray.1, core.1);
        assert_eq!(spray.2 * 0.5, core.2);
    }
    assert_eq!(
        first
            .iter()
            .filter(|p| p.0 == SheetId::MuzzleAlternate)
            .count(),
        8
    );
    assert_eq!(first, sample(102.));
    assert_ne!(first, sample(111.));
    assert_eq!(first, sample(102.));
    assert_eq!(sample(164.), []);
}

#[test]
fn concrete_impact_follows_impact_concrete_child_base_vpcf() {
    use super::{spawn_weapon::concrete_base_vpcf as base, types::ImpactEvent};
    use crate::decals_gpu::SurfaceMaterialKind;
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let before = fx.particles.len();
    fx.spawn_impact_fx(&ImpactEvent {
        start_world: Vec3::new(0.0, 48.0, 0.0),
        end_world: Vec3::new(0.0, 0.0, -80.0),
        normal_world: Vec3::Y,
        material: SurfaceMaterialKind::Concrete,
        seed: 0x5EED,
    });
    let dust: Vec<_> = fx.particles[before..]
        .iter()
        .filter(|p| p.sheet == SheetId::ImpactDust)
        .collect();
    assert_eq!(dust.len(), base::MAX_PARTICLES as usize);
    let [vmin, vmax] = base::VELOCITY;
    for p in dust {
        assert!(within(base::LIFE, p.life));
        assert!(within(base::ALPHA, p.color[3]));
        // Source Z `C_INIT_VelocityRandom` runs along the impact normal (renderer +Y here).
        assert!(within([vmin[2], vmax[2]], p.vel.y));
        assert!((p.gravity + base::SMOKE_GRAVITY_Z).abs() < 1e-3);
        assert!((p.drag - base::DRAG * 30.0).abs() < 1e-3);
    }
}
