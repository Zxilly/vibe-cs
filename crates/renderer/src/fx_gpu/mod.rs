//! Complete CS2 Combat FX, Particle Engine, Ribbon Trails, and 3D Projectile/Debris Engine
//! (`CombatFxSystem`) + shared `FxParticlePipelines` (also used by `GroundFireSystem`).
//!
//! Features:
//! - Consumes `NativeUtilitySprites` animated sprite sheets & 22 `.vpcf_c` particle profiles.
//! - Weapon-specific muzzle flash, smoke, and sparks anchored to
//!   world-space MDAT muzzle transforms.
//! - 6-material bullet impacts (concrete, metal, wood, glass, dirt, water).
//! - Blood spray, headshot mist, and metallic helmet dink sparks.
//! - 60Hz rigid-body physics for spinning brass shell casings and dropped magazines (`WPN_DROP_MAG`)
//!   bouncing on `WorldCollisionBvh`.
//! - HE fireball, shockwave debris, bright core flare & anamorphic lens glow; Flashbang burst
//!   & expanding ring; Decoy muzzle pops.
//! - 3D spinning flying grenades with team-tinted ribbon trails.
//! - Planted C4 blinking red LED with exact CS2 accelerating beep tempo, ground cookie, dynamic
//!   red point light, and detonation flash/shockwave.
//! - 90Hz breakable prop debris physics (glass shards, wood planks, metal plates + dust puffs).
//! - Deterministic reset/re-simulation guard on backward tick seek or round change.

mod casings;
mod geometry;
mod grenade_fx;
mod he_blast;
mod he_blast_children;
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

use std::collections::HashMap;

use glam::Vec3;
use vibe_cs_source_assets::{NativeUtilitySprites, ParticleProfiles};

use crate::{decals_gpu::WorldCollisionBvh, gpu::GpuContext};

use geometry::{build_box_mesh, build_cylinder_mesh};
use pipeline::FxMeshInstance;
use types::{
    ActiveParticle, DrawBatch, MAX_MESH_INSTANCES, MAX_SPRITE_QUADS, SHEET_COUNT, StaticMeshGpu,
};

pub use casings::{MAX_ROUND_CASINGS, brass_eject_origin};
pub use geometry::c4_led_blink_pulse;
pub use he_blast::{HE_DEBRIS_CHUNKS, HE_SHOCKWAVE_DOME_RADIUS};
pub(crate) use pipeline::FxFrameUniforms;
pub use pipeline::{FxParticlePipelines, FxSpriteVertex};
pub use sprite_sheet::{
    GpuSpriteSheet, append_barrel_aligned_quad, append_billboard_quad, append_oriented_quad,
    append_tapered_ribbon_quad, sample_sequence_frame,
};
#[allow(unused_imports)]
pub(crate) use sprite_sheet::{create_sheet_bind_group, make_soft_radial_texture};
pub use tracers::{combat_shot_has_tracer, evaluate_tracer_segment};
pub use types::{
    BombEvent, BombEventKind, BreakableEvent, CombatFrameInput, DebrisShard, DynamicPointLight,
    FireEvent, FlyingGrenadeState, FxRenderParams, GrenadeDetonateEvent, GrenadeKind, HurtEvent,
    ImpactEvent, KillEvent, MagDropEvent, PlantedC4State, ProjectedMuzzle, RigidBodyProp,
    ScreenHit, TracerInput, WeaponAttachmentTransforms,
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

    casing_mesh: StaticMeshGpu,
    mag_mesh: StaticMeshGpu,
    debris_mesh: StaticMeshGpu,

    // Simulation state
    last_round: u32,
    last_tick: f64,
    sim_time_sec: f32,
    casing_accum: f32,
    debris_accum: f32,
    trail_accum: f32,
    molotov_wick_accum: f32,
    particles: Vec<ActiveParticle>,
    // Re-evaluated at the live attachment rather than integrated in world space.
    muzzle_flashes: Vec<ActiveParticle>,
    screen_hits: Vec<ScreenHit>,
    screen_indices: std::ops::Range<u32>,
    casings_and_mags: Vec<RigidBodyProp>,
    debris_shards: Vec<DebrisShard>,
    flying_grenades: Vec<FlyingGrenadeState>,
    prev_grenade_vel: HashMap<u64, Vec3>,
    last_bounce_time: HashMap<u64, f32>,
    planted_c4: Option<PlantedC4State>,
    tracers: Vec<TracerInput>,
    point_lights: Vec<DynamicPointLight>,

    // Prepared draw data
    cpu_sprite_verts: Vec<FxSpriteVertex>,
    cpu_sprite_indices: Vec<u32>,
    draw_batches: Vec<DrawBatch>,
    casing_instances: Vec<FxMeshInstance>,
    mag_instances: Vec<FxMeshInstance>,
    debris_instances: Vec<FxMeshInstance>,
    prepared_frame_bg: Option<wgpu::BindGroup>,
    prepared_frame_depth: Option<wgpu::TextureView>,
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
            .field("flying_grenades", &self.flying_grenades.len())
            .field("point_lights", &self.point_lights.len())
            .finish_non_exhaustive()
    }
}

impl CombatFxSystem {
    /// Creates a `CombatFxSystem` populated with all CS2 sprite sheets & 22 `.vpcf_c` profiles.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count);
        let bgl = &pipelines.sheet_bgl;
        let sheets = vec![
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_fire, "fx-muzzle-fire"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_flame, "fx-muzzle-flame"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_smoke, "fx-muzzle-smoke"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.impact_spark, "fx-impact-spark"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.impact_dust, "fx-impact-dust"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.blood_spray, "fx-blood-spray"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.headshot, "fx-headshot"),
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
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_alternate, "fx-muzzle-alt"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.screen_blood, "fx-screen-blood"),
        ];
        Self::from_parts(gpu, pipelines, sheets, sprites.particles.clone())
    }

    /// Creates a `CombatFxSystem` backed by procedural textures (for headless tests or no-VPK mode).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count);
        let sheets = (0..SHEET_COUNT)
            .map(|i| GpuSpriteSheet::procedural(gpu, &pipelines.sheet_bgl, &format!("fx-proc-{i}")))
            .collect();
        Self::from_parts(gpu, pipelines, sheets, ParticleProfiles::default())
    }

    fn from_parts(
        gpu: &GpuContext,
        pipelines: FxParticlePipelines,
        sheets: Vec<GpuSpriteSheet>,
        profiles: ParticleProfiles,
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

        let casing_mesh = build_cylinder_mesh(device, 7, 0.14, 0.11, 0.68);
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
            casing_mesh,
            mag_mesh,
            debris_mesh,
            last_round: u32::MAX,
            last_tick: f64::NEG_INFINITY,
            sim_time_sec: 0.0,
            casing_accum: 0.0,
            debris_accum: 0.0,
            trail_accum: 0.0,
            molotov_wick_accum: 0.0,
            particles: Vec::with_capacity(512),
            muzzle_flashes: Vec::with_capacity(12),
            screen_hits: Vec::new(),
            screen_indices: 0..0,
            casings_and_mags: Vec::with_capacity(128),
            debris_shards: Vec::with_capacity(192),
            flying_grenades: Vec::new(),
            prev_grenade_vel: HashMap::new(),
            last_bounce_time: HashMap::new(),
            planted_c4: None,
            tracers: Vec::with_capacity(32),
            point_lights: Vec::with_capacity(16),
            cpu_sprite_verts: Vec::with_capacity(2048),
            cpu_sprite_indices: Vec::with_capacity(3072),
            draw_batches: Vec::with_capacity(32),
            casing_instances: Vec::with_capacity(96),
            mag_instances: Vec::with_capacity(32),
            debris_instances: Vec::with_capacity(192),
            prepared_frame_bg: None,
            prepared_frame_depth: None,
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
        self.particles.clear();
        self.muzzle_flashes.clear();
        self.casings_and_mags.clear();
        self.debris_shards.clear();
        self.flying_grenades.clear();
        self.prev_grenade_vel.clear();
        self.last_bounce_time.clear();
        self.planted_c4 = None;
        self.tracers.clear();
        self.point_lights.clear();
        self.casing_accum = 0.0;
        self.debris_accum = 0.0;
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
        self.particles.len() + self.muzzle_flashes.len()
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
        if self.last_round != input.round_index
            || !self.last_tick.is_finite()
            || input.tick < self.last_tick - 1e-3
        {
            self.reset();
            self.last_round = input.round_index;
            self.last_tick = input.tick;
        } else {
            let delta_sec = ((input.tick - self.last_tick) / tick_rate) as f32;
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
        for ev in &input.hurt_events {
            self.spawn_hurt_fx(ev);
        }
        for ev in &input.kill_events {
            self.spawn_kill_fx(ev);
        }
        for ev in &input.grenade_detonates {
            self.spawn_grenade_detonate_fx(ev);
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

        // 2) Update flying grenades, bounce sparks, fire-grenade trails/lights, POV wick flame & tracers.
        self.detect_grenade_bounces(&input.flying_grenades, dt, bvh);
        self.flying_grenades.clone_from(&input.flying_grenades);
        self.emit_grenade_trail_embers(&input.flying_grenades, dt);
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
            self.particles.retain(|p| p.age < p.life);

            // 5) Fixed 60Hz rigid-body physics for brass shell casings and dropped magazines.
            self.step_casings_60hz(dt, bvh);

            // 6) Fixed 90Hz rigid-body physics for shattered breakable debris shards.
            self.step_debris_90hz(dt, bvh);
        }

        // Fire packets already carry their sub-frame age. Applying dt a second
        // time would skip their first image and replay a whole burst on a seek.
        self.muzzle_flashes.clear();
        for ev in &input.fire_events {
            self.spawn_muzzle_fx(ev, input.light_delay_sec);
        }
        self.muzzle_flashes.retain(|p| p.age < p.life);
    }
}

impl ActiveParticle {
    fn advance(&mut self, dt: f32) {
        self.age += dt;
        self.vel.y -= self.gravity * dt;
        self.vel *= (1.0 - self.drag * dt).clamp(0.0, 1.0);
        self.pos += self.vel * dt;
        self.roll += self.spin * dt;
    }
}
