//! Complete CS2 Combat FX, Particle Engine, Ribbon Trails, and 3D Projectile/Debris Engine
//! (`CombatFxSystem`) + shared `FxParticlePipelines` (also used by `GroundFireSystem`).
//!
//! Features:
//! - Consumes `NativeUtilitySprites` animated sprite sheets and `.vpcf_c` particle profiles.
//! - Weapon-specific muzzle flash, smoke, and sparks anchored to
//!   world-space MDAT muzzle transforms.
//! - 6-material bullet impacts (concrete, metal, wood, glass, dirt, water).
//! - Blood spray, headshot mist, and metallic helmet dink sparks.
//! - 60Hz rigid-body physics for spinning brass shell casings and dropped magazines (`WPN_DROP_MAG`)
//!   bouncing on `WorldCollisionBvh`.
//! - HE fireball, shockwave debris, bright core flare & anamorphic lens glow; Flashbang burst
//!   & expanding ring; Decoy muzzle pops.
//! - Molotov flight light, burning wick and trail.
//! - Planted C4 blinking red LED with exact CS2 accelerating beep tempo, ground cookie, dynamic
//!   red point light, and detonation flash/shockwave.
//! - 90Hz breakable prop debris physics (glass shards, wood planks, metal plates + dust puffs).
//! - Deterministic reset/re-simulation guard on backward tick seek or round change.

mod blood;
mod casings;
mod geometry;
mod grenade_fx;
mod he_blast;
mod he_blast_children;
mod helmet;
mod muzzle_bloom;
mod physics;
mod pipeline;
mod render;
mod screen_damage;
mod spawn_events;
mod spawn_weapon;
mod sprite_sheet;
mod tracers;
mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_casings;
#[cfg(test)]
mod tests_grenades;
#[cfg(test)]
mod tests_he_vpcf;

use glam::Vec3;
use vibe_cs_source_assets::{NativeCasings, NativeUtilitySprites, ParticleProfiles};

use crate::{decals_gpu::WorldCollisionBvh, gpu::GpuContext};

use geometry::{build_box_mesh, build_casing_meshes};
use pipeline::FxMeshInstance;
use types::{
    ActiveParticle, DrawBatch, FlashExposure, MAX_MESH_INSTANCES, MAX_SPRITE_QUADS, SHEET_COUNT,
    StaticMeshGpu,
};

pub use casings::{MAX_ROUND_CASINGS, brass_eject_origin};
pub use geometry::c4_led_blink_pulse;
pub use he_blast::{HE_DEBRIS_CHUNKS, HE_SHOCKWAVE_DOME_RADIUS};
pub(crate) use pipeline::FxFrameUniforms;
pub use pipeline::{FxParticlePipelines, FxSpriteVertex};
pub(crate) use spawn_weapon::weapon_frame_start;
pub(crate) use sprite_sheet::{
    CardSample, create_sheet_bind_group, motion_rects, motion_sequence, motion_uv,
    sample_blended_card,
};
pub use sprite_sheet::{
    GpuSpriteSheet, append_barrel_aligned_quad, append_billboard_quad, append_oriented_quad,
    append_tapered_ribbon_quad, sample_sequence_frame,
};
pub use tracers::{combat_shot_has_tracer, evaluate_tracer_segment};
pub use types::{
    BombEvent, BombEventKind, BreakableEvent, CasingPose, CombatFrameInput, DebrisShard,
    DynamicPointLight, EjectionPort, FireEvent, FlyingGrenadeState, FxRenderParams,
    GrenadeDetonateEvent, GrenadeKind, HurtEvent, ImpactEvent, MagDropEvent, PlantedC4State,
    ProjectedMuzzle, RigidBodyProp, ScreenHit, TracerInput, WeaponAttachmentTransforms,
};

/// Complete CS2 Combat FX, Particle, Ribbon, and 3D Projectile/Casing/Debris GPU System.
pub struct CombatFxSystem {
    pipelines: FxParticlePipelines,
    sheets: Vec<GpuSpriteSheet>,
    profiles: ParticleProfiles,

    frame_buf: wgpu::Buffer,
    map_fog: [[f32; 4]; 3],
    sprite_vb: wgpu::Buffer,
    sprite_ib: wgpu::Buffer,
    instance_buf: wgpu::Buffer,

    casing_meshes: Vec<StaticMeshGpu>,
    mag_mesh: StaticMeshGpu,
    debris_mesh: StaticMeshGpu,

    // Simulation state
    last_round: u32,
    last_tick: f64,
    sim_time_sec: f32,
    trail_accum: f32,
    molotov_wick_accum: f32,
    particles: Vec<ActiveParticle>,
    // Sample blood from replay time, including on a seek.
    sampled_particles: Vec<ActiveParticle>,
    // Re-evaluated at the live attachment rather than integrated in world space.
    muzzle_flashes: Vec<ActiveParticle>,
    screen_hits: Vec<ScreenHit>,
    screen_indices: std::ops::Range<u32>,
    casings_and_mags: Vec<RigidBodyProp>,
    debris_shards: Vec<DebrisShard>,
    planted_c4: Option<PlantedC4State>,
    tracers: Vec<TracerInput>,
    capture_frame_sec: f32,
    tracer_batches: std::ops::Range<usize>,
    tracer_smoke_bg: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    point_lights: Vec<DynamicPointLight>,

    // Prepared draw data
    cpu_sprite_verts: Vec<FxSpriteVertex>,
    cpu_sprite_indices: Vec<u32>,
    draw_batches: Vec<DrawBatch>,
    muzzle_bloom: [Vec<muzzle_bloom::Batch>; 2],
    prepared_frame_bg: Option<wgpu::BindGroup>,
    prepared_frame_depth: Option<wgpu::TextureView>,
    pov_bloom_bg: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    /// Frame bind group for opaque meshes: binds the fallback depth so the meshes can render
    /// inside the depth-writing opaque pass without sampling the attached scene depth.
    prepared_mesh_frame_bg: Option<wgpu::BindGroup>,
}

impl std::fmt::Debug for CombatFxSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CombatFxSystem")
            .field("particles", &self.particles.len())
            .field("casings_and_mags", &self.casings_and_mags.len())
            .field("debris_shards", &self.debris_shards.len())
            .field("point_lights", &self.point_lights.len())
            .finish_non_exhaustive()
    }
}

impl CombatFxSystem {
    /// Creates a `CombatFxSystem` populated with native CS2 sprite sheets and particle profiles.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count, Some(sprites));
        let bgl = &pipelines.sheet_bgl;
        let upload = |tex| {
            crate::decals_gpu::upload_native_texture_2d(
                &gpu.device,
                &gpu.queue,
                tex,
                true,
                gpu.has_bc_compression,
            )
        };
        let noise = |tex| {
            upload(tex).unwrap_or_else(|| {
                sprite_sheet::make_soft_radial_texture(&gpu.device, &gpu.queue, 1)
            })
        };
        let rope = |image, noise: &wgpu::TextureView, label: &str| {
            GpuSpriteSheet::single_frame(gpu, bgl, image, Some(noise), label)
        };
        let tintable = upload(&sprites.tracer_tintable);
        let worley = noise(&sprites.tracer_worley);
        let sheets = vec![
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_fire, "fx-muzzle-fire"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_flame, "fx-muzzle-flame"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_smoke, "fx-muzzle-smoke"),
            GpuSpriteSheet::from_native_with_layer(
                gpu,
                bgl,
                &sprites.impact_spark,
                true,
                upload(&sprites.tracer_gradients[1]).as_ref(),
                "fx-impact-spark",
            ),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.impact_dust, "fx-impact-dust"),
            GpuSpriteSheet::from_native_with_layers(
                gpu,
                bgl,
                &sprites.blood_spray,
                true,
                None,
                upload(&sprites.blood_breakup_tile).as_ref(),
                "fx-blood-spray",
            ),
            rope(
                upload(&sprites.tracer_rope),
                &noise(&sprites.tracer_noise),
                "fx-tracer-smg",
            ),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.he_flare, "fx-he-flare"),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.he_lens, "fx-he-lens"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.he_fireball_smoke, "fx-he-smoke"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.he_fireball_flame, "fx-he-flame"),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.c4_led, "fx-c4-led"),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.c4_cookie, "fx-c4-cookie"),
            sprites.flash_sprite.as_ref().map_or_else(
                || GpuSpriteSheet::from_texture(gpu, bgl, &sprites.he_flare, "fx-flash-fallback"),
                |tex| GpuSpriteSheet::from_texture(gpu, bgl, tex, "fx-flash-sprite"),
            ),
            GpuSpriteSheet::from_texture_with_srgb(gpu, bgl, &sprites.tracer, false, "fx-tracer"),
            GpuSpriteSheet::with_motion_and_layer(
                gpu,
                bgl,
                &sprites.muzzle_alternate,
                &sprites.blood_mist_motion,
                upload(&sprites.blood_gaussian).as_ref(),
                "fx-muzzle-alt",
            ),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.screen_blood, "fx-screen-blood"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_beam, "fx-muzzle-beam"),
            GpuSpriteSheet::with_motion_and_layer(
                gpu,
                bgl,
                &sprites.blood_top,
                &sprites.blood_top_motion,
                upload(&sprites.blood_breakup_tile).as_ref(),
                "fx-blood-top",
            ),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.blood_core, "fx-blood-core"),
            sprites.screen_glow.as_ref().map_or_else(
                || GpuSpriteSheet::procedural(gpu, bgl, "fx-screen-glow"),
                |glow| GpuSpriteSheet::from_native(gpu, bgl, glow, "fx-screen-glow"),
            ),
            GpuSpriteSheet::with_motion(
                gpu,
                bgl,
                &sprites.blood_trail_low,
                &sprites.blood_trail_low_motion,
                "fx-blood-trail-low",
            ),
            GpuSpriteSheet::with_motion(
                gpu,
                bgl,
                &sprites.blood_trail_med,
                &sprites.blood_trail_med_motion,
                "fx-blood-trail-med",
            ),
            GpuSpriteSheet::with_motion(
                gpu,
                bgl,
                &sprites.blood_trail_high,
                &sprites.blood_trail_high_motion,
                "fx-blood-trail-high",
            ),
            // The additive trail filters the loose spark in linear light.
            // Muzzle sparks and grenade fragments still read the raw bytes.
            GpuSpriteSheet::single_frame(
                gpu,
                bgl,
                upload(&sprites.tracer),
                upload(&sprites.tracer_gradients[0]).as_ref(),
                "fx-tracer-trail",
            ),
            rope(
                tintable.clone(),
                &noise(&sprites.tracer_simplex),
                "fx-tracer-aug",
            ),
            rope(tintable, &worley, "fx-tracer-machine"),
            rope(
                upload(&sprites.tracer_machine_bloom),
                &worley,
                "fx-tracer-machine-bloom",
            ),
        ];
        Self::from_parts(
            gpu,
            pipelines,
            sheets,
            sprites.particles.clone(),
            Some(&sprites.casings),
        )
    }

    /// Creates a `CombatFxSystem` backed by procedural textures (for headless tests or no-VPK mode).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count, None);
        let blank = sprite_sheet::make_soft_radial_texture(&gpu.device, &gpu.queue, 1);
        let sheets = (0..SHEET_COUNT)
            .map(|i| {
                GpuSpriteSheet::single_frame(
                    gpu,
                    &pipelines.sheet_bgl,
                    None,
                    Some(&blank),
                    &format!("fx-proc-{i}"),
                )
            })
            .collect();
        Self::from_parts(gpu, pipelines, sheets, ParticleProfiles::default(), None)
    }

    fn from_parts(
        gpu: &GpuContext,
        pipelines: FxParticlePipelines,
        sheets: Vec<GpuSpriteSheet>,
        profiles: ParticleProfiles,
        casings: Option<&NativeCasings>,
    ) -> Self {
        let device = &gpu.device;

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-frame-uniforms"),
            size: std::mem::size_of::<FxFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-sprite-vb"),
            size: (MAX_SPRITE_QUADS * 4 * std::mem::size_of::<FxSpriteVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-sprite-ib"),
            size: (MAX_SPRITE_QUADS * 6 * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-mesh-instances"),
            size: (MAX_MESH_INSTANCES * std::mem::size_of::<FxMeshInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let casing_meshes = casings.map_or_else(
            || vec![build_box_mesh(device, Vec3::new(0.34, 0.14, 0.14))],
            |casings| build_casing_meshes(gpu, &pipelines.mesh_material_bgl, casings),
        );
        let mag_mesh = build_box_mesh(device, Vec3::new(0.95, 3.1, 0.48));
        let debris_mesh = build_box_mesh(device, Vec3::new(1.0, 0.35, 0.85));

        Self {
            pipelines,
            sheets,
            profiles,
            frame_buf,
            map_fog: [[0.0; 4]; 3],
            sprite_vb,
            sprite_ib,
            instance_buf,
            casing_meshes,
            mag_mesh,
            debris_mesh,
            last_round: u32::MAX,
            last_tick: f64::NEG_INFINITY,
            sim_time_sec: 0.0,
            trail_accum: 0.0,
            molotov_wick_accum: 0.0,
            particles: Vec::with_capacity(512),
            sampled_particles: Vec::new(),
            muzzle_flashes: Vec::with_capacity(12),
            screen_hits: Vec::new(),
            screen_indices: 0..0,
            casings_and_mags: Vec::with_capacity(128),
            debris_shards: Vec::with_capacity(192),
            planted_c4: None,
            tracers: Vec::with_capacity(32),
            capture_frame_sec: 0.,
            tracer_batches: 0..0,
            tracer_smoke_bg: None,
            point_lights: Vec::with_capacity(16),
            cpu_sprite_verts: Vec::with_capacity(2048),
            cpu_sprite_indices: Vec::with_capacity(3072),
            draw_batches: Vec::with_capacity(32),
            muzzle_bloom: Default::default(),
            prepared_frame_bg: None,
            prepared_frame_depth: None,
            pov_bloom_bg: None,
            prepared_mesh_frame_bg: None,
        }
    }

    /// Clears all transient particles, 60Hz casings/mags, 90Hz debris, and point lights.
    /// Active map gradient fog packed as `[grad_fog, grad_fog_height, grad_fog_color]` from the map's
    /// `LightingUniforms` (all zero = no fog).
    pub fn set_map_fog(&mut self, fog: [[f32; 4]; 3]) {
        self.map_fog = fog;
    }

    pub fn reset(&mut self) {
        self.screen_hits.clear();
        self.screen_indices = 0..0;
        self.muzzle_bloom.iter_mut().for_each(Vec::clear);
        self.particles.clear();
        self.sampled_particles.clear();
        self.muzzle_flashes.clear();
        self.casings_and_mags.clear();
        self.debris_shards.clear();
        self.planted_c4 = None;
        self.tracers.clear();
        self.tracer_batches = 0..0;
        self.point_lights.clear();
        self.trail_accum = 0.0;
        self.molotov_wick_accum = 0.0;
        self.sim_time_sec = 0.0;
    }

    /// Active dynamic point lights (HE/flashbang bursts, C4 blinking LED &
    /// explosion) ready for `shadows_gpu`.
    #[must_use]
    pub fn dynamic_point_lights(&self) -> &[DynamicPointLight] {
        &self.point_lights
    }

    /// Active 60Hz rigid-body shell casings and dropped magazines.
    #[must_use]
    pub fn casings_and_mags(&self) -> &[RigidBodyProp] {
        &self.casings_and_mags
    }

    /// Active 90Hz breakable prop debris shards.
    #[must_use]
    pub fn debris_shards(&self) -> &[DebrisShard] {
        &self.debris_shards
    }

    /// Active combat billboard particles.
    #[must_use]
    pub fn particle_count(&self) -> usize {
        self.particles.len() + self.muzzle_flashes.len() + self.sampled_particles.len()
    }

    /// Advances all combat FX simulations for a replay frame with deterministic seek/round reset.
    pub fn step(&mut self, input: &CombatFrameInput, bvh: Option<&WorldCollisionBvh>) {
        let tick_rate = if input.tick_rate > 1.0 {
            input.tick_rate
        } else {
            64.0
        };

        // Deterministic reset / re-simulation guard on round change, backward seek, or large jump.
        let mut dt = 0.0_f32;
        let mut event_dt = 0.0_f32;
        if self.last_round != input.round_index
            || !self.last_tick.is_finite()
            || input.tick < self.last_tick - 1e-3
        {
            self.reset();
            self.last_round = input.round_index;
            self.last_tick = input.tick;
        } else {
            let delta_sec = ((input.tick - self.last_tick) / tick_rate) as f32;
            // Animation markers use the entire interval crossed by a seek.
            // Only the continuing physics simulation caps its step.
            event_dt = delta_sec;
            if delta_sec > 2.5 {
                self.reset();
            } else {
                dt = delta_sec.clamp(0.0, 0.25);
            }
            self.last_tick = input.tick;
        }
        self.screen_hits.clone_from(&input.screen_hits);
        self.sim_time_sec += dt;
        self.point_lights.clear();

        // 1) Process structured combat events.
        for ev in &input.impact_events {
            self.spawn_impact_fx(ev);
        }
        self.sampled_particles.clear();
        self.capture_frame_sec = input.capture_frame_sec;
        for ev in &input.hurt_events {
            self.spawn_hurt_fx(ev);
        }
        for ev in &input.mag_drops {
            self.spawn_dropped_mag(ev);
        }
        for ev in &input.breakables {
            self.spawn_breakable_debris(ev);
        }
        for ev in &input.bomb_events {
            if ev.kind == BombEventKind::Exploded {
                self.spawn_c4_explosion_fx(ev.position_world, ev.seed);
            }
        }

        // A projectile velocity reversal alone does not dispatch a bullet impact.
        self.emit_molotov_trails(&input.flying_grenades, dt);
        self.sampled_particles.retain(ActiveParticle::visible);
        self.emit_pov_molotov_wick_flame(input.pov_molotov_wick_world, dt);
        self.tracers.clone_from(&input.tracers);

        // 3) Update planted C4 state & accelerating CS2 LED blink light.
        self.planted_c4 = input.planted_c4;
        if let Some(c4) = self.planted_c4 {
            self.emit_c4_lights(&c4);
        }

        // 4) Step particles.
        if dt > 0.0 {
            for p in &mut self.particles {
                p.advance(dt);
            }

            // 5) Fixed 60Hz rigid-body physics for brass shell casings and dropped magazines.
            self.step_casings_60hz(dt, bvh);

            // 6) Fixed 90Hz rigid-body physics for shattered breakable debris shards.
            for shard in &mut self.debris_shards {
                shard.advance(dt, bvh);
            }
        }

        // The first presentation can be a fraction of a frame after a burst
        // or a seek into it. Apply only that elapsed interval to new emitters.
        for ev in &input.grenade_detonates {
            let particles = self.particles.len();
            let debris = self.debris_shards.len();
            let lights = self.point_lights.len();
            self.spawn_grenade_detonate_fx(ev);
            for p in &mut self.particles[particles..] {
                p.advance(ev.age_sec);
            }
            for shard in &mut self.debris_shards[debris..] {
                shard.advance(ev.age_sec, bvh);
            }
            // Do not replay the initial flash of light on an older explosion.
            if ev.age_sec >= input.capture_frame_sec.max(1. / tick_rate as f32) {
                self.point_lights.truncate(lights);
            }
        }
        self.particles.retain(ActiveParticle::visible);
        self.debris_shards.retain(|s| s.age < s.life);

        // Fire packets already carry their sub-frame age. Applying dt a second
        // time would skip their first image and replay a whole burst on a seek.
        self.muzzle_flashes.clear();
        for ev in &input.fire_events {
            if ev.age_sec <= 0.35 {
                self.spawn_muzzle_fx(ev, input.capture_frame_sec);
            }
            self.spawn_brass_casing(ev, event_dt, bvh);
        }
        self.muzzle_flashes.retain(ActiveParticle::visible);
    }
}

impl ActiveParticle {
    /// Closed-form motion makes a seek into a burst match incremental playback.
    fn integrate_motion(&mut self, age: f32) {
        let (travel, fall) = if self.drag > 0.0 {
            let travel = -(-self.drag * age).exp_m1() / self.drag;
            (travel, (age - travel) / self.drag)
        } else {
            (age, 0.5 * age * age)
        };
        let displacement = self.vel * travel - Vec3::Y * self.gravity * fall;
        self.pos += displacement;
        // The length of a ribbon depends on the velocity at presentation.
        self.vel -= displacement * self.drag + Vec3::Y * self.gravity * age;
        self.roll += self.spin * age;
        self.age += age;
    }

    fn visible(&self) -> bool {
        let start = match self.exposure {
            FlashExposure::Locked { step, .. } => self.age - step,
            _ => self.age,
        };
        start < self.life
    }

    fn advance(&mut self, mut dt: f32) {
        // Detached particles persist between updates. Apply the same clock
        // used by burst_clock on a seek, consuming the opening hold once.
        if let FlashExposure::Detached { hold } = &mut self.exposure {
            let held = (*hold).min(dt);
            *hold -= held;
            dt -= held;
        }
        self.integrate_motion(dt);
    }
}
