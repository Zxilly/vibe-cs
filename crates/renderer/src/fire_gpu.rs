//! Molotov & Incendiary Ground Fire System (`GroundFireSystem`).
//!
//! Features:
//! - Consumes `NativeUtilitySprites` animated fire sprite sheets (`fire`, `molotov_outline`,
//!   `incendiary_outline`, `molotov_center`, `incendiary_gas`, `ct_ignition_burst`) and
//!   SNAP CS2 fire templates (`fire_edge`, `fire_filler`).
//! - Projects fire cells onto map surfaces via [`WorldCollisionBvh`] with wall & stair climbing.
//! - Authentic CS2 visual distinction between CT `FireKind::Incendiary` (bright blue-white
//!   initial ignition burst, pressurized fuel spray, pale high-temp core) and T `FireKind::Molotov`
//!   (deep amber-orange fuel splash, blazing warm tongues, rich ember outline).
//! - Exposed perimeter glowing ground ember outlines reconstructed from active flame footprints.
//! - Smoke proximity attenuation (extinguish/dim flames inside or near active smoke clouds).
//! - Emits flickering [`DynamicPointLight`]s for `shadows_gpu` and renders via `fx_particles.wgsl`!

use glam::Vec3;
use vibe_cs_source_assets::{NativeFireTemplate, NativeUtilitySprites};

use crate::{
    camera::source_to_world,
    decals_gpu::WorldCollisionBvh,
    fx_gpu::{
        DynamicPointLight, FxFrameUniforms, FxParticlePipelines, FxRenderParams, FxSpriteVertex,
        GpuSpriteSheet, append_billboard_quad, append_oriented_quad,
    },
    gpu::GpuContext,
    smoke_gpu::VolumetricSmokeSystem,
};

const MAX_FIRE_QUADS: usize = 3072;
const FALLBACK_FLAME_COUNT: usize = 11;
const OUTLINE_SECTORS: usize = 6;
const OUTLINE_RADIUS: f32 = 30.0;
const CLIMB_PROBE_RAYS: usize = 8;
const CLIMB_REACH: f32 = 36.0;

/// Fire team/grenade variant controlling CT vs T color & ignition profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireKind {
    /// Terrorist glass bottle molotov: warm amber-orange fuel splash & flames.
    Molotov,
    /// Counter-Terrorist incendiary: intense blue-white ignition burst & pressurized gas flame.
    Incendiary,
}

impl FireKind {
    /// Parses a utility kind string (`"incendiary"` vs `"molotov"`).
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        if name.to_ascii_lowercase().contains("inc") {
            Self::Incendiary
        } else {
            Self::Molotov
        }
    }
}

/// Active molotov or incendiary inferno patch input for one frame.
#[derive(Debug, Clone)]
pub struct GroundFireInput {
    pub id: u64,
    pub kind: FireKind,
    /// Detonation origin in Source Z-up coordinates.
    pub origin_source: [f32; 3],
    /// Individual burning flame positions from demo replay (Source Z-up). If empty, a golden-angle
    /// CS2 footprint is generated automatically around `origin_source`.
    pub flames_source: Vec<[f32; 3]>,
    /// Radius used for fallback flame layout (default ~140 CS2 units).
    pub radius: f32,
    /// Elapsed seconds since ignition.
    pub age_sec: f32,
    /// Total lifetime in seconds (CS2 standard: ~7.0s).
    pub duration_sec: f32,
    /// Overall alpha/visibility multiplier (`0.0..=1.0`).
    pub alpha: f32,
}

impl GroundFireInput {
    /// Creates a ground fire input with CS2 defaults.
    #[must_use]
    pub fn new(id: u64, kind: FireKind, origin_source: [f32; 3], age_sec: f32) -> Self {
        Self {
            id,
            kind,
            origin_source,
            flames_source: Vec::new(),
            radius: 140.0,
            age_sec,
            duration_sec: 7.0,
            alpha: 1.0,
        }
    }
}

/// One generated fire particle ready for GPU upload or inspection in tests.
#[derive(Debug, Clone, Copy)]
pub struct FireParticle {
    pub pos_world: Vec3,
    pub width: f32,
    pub height: f32,
    pub roll_rad: f32,
    pub color: [f32; 4],
    pub sheet: FireSheetId,
    pub frame_t: f32,
    pub ground_aligned: bool,
    pub wall_normal: Option<Vec3>,
}

/// Sheet index corresponding to CS2's 6 compiled inferno sprite sheets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireSheetId {
    MainFire = 0,
    MolotovOutline = 1,
    IncendiaryOutline = 2,
    MolotovCenter = 3,
    IncendiaryGas = 4,
    CtIgnitionBurst = 5,
}

const FIRE_SHEET_COUNT: usize = 6;

struct FireBatch {
    sheet_idx: usize,
    index_start: u32,
    index_count: u32,
}

/// Complete CS2 Molotov & Incendiary Ground Fire GPU System rendering via `fx_particles.wgsl`.
pub struct GroundFireSystem {
    pipelines: FxParticlePipelines,
    sheets: Vec<GpuSpriteSheet>,
    edge_template: Option<NativeFireTemplate>,
    filler_template: Option<NativeFireTemplate>,

    frame_buf: wgpu::Buffer,
    sprite_vb: wgpu::Buffer,
    sprite_ib: wgpu::Buffer,

    particles: Vec<FireParticle>,
    point_lights: Vec<DynamicPointLight>,
    cpu_verts: Vec<FxSpriteVertex>,
    cpu_indices: Vec<u32>,
    batches: Vec<FireBatch>,
    prepared_frame_bg: Option<wgpu::BindGroup>,
}

impl std::fmt::Debug for GroundFireSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroundFireSystem")
            .field("particles", &self.particles.len())
            .field("point_lights", &self.point_lights.len())
            .field("has_snap_templates", &self.edge_template.is_some())
            .finish_non_exhaustive()
    }
}

impl GroundFireSystem {
    /// Creates a `GroundFireSystem` using real CS2 fire sprite sheets and SNAP fire templates.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count);
        let bgl = &pipelines.sheet_bgl;
        let sheets = vec![
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.fire, "fire-main"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.molotov_outline, "fire-molo-outline"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.incendiary_outline, "fire-inc-outline"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.molotov_center, "fire-molo-center"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.incendiary_gas, "fire-inc-gas"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.ct_ignition_burst, "fire-ct-burst"),
        ];
        Self::from_parts(
            gpu,
            pipelines,
            sheets,
            Some(sprites.fire_edge.clone()),
            Some(sprites.fire_filler.clone()),
        )
    }

    /// Creates a procedural fallback `GroundFireSystem` (for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count);
        let sheets = (0..FIRE_SHEET_COUNT)
            .map(|i| GpuSpriteSheet::procedural(gpu, &pipelines.sheet_bgl, &format!("fire-proc-{i}")))
            .collect();
        Self::from_parts(gpu, pipelines, sheets, None, None)
    }

    fn from_parts(
        gpu: &GpuContext,
        pipelines: FxParticlePipelines,
        sheets: Vec<GpuSpriteSheet>,
        edge_template: Option<NativeFireTemplate>,
        filler_template: Option<NativeFireTemplate>,
    ) -> Self {
        let device = &gpu.device;
        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-frame-uniforms"),
            size: std::mem::size_of::<FxFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-sprite-vb"),
            size: (MAX_FIRE_QUADS * 4 * std::mem::size_of::<FxSpriteVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-sprite-ib"),
            size: (MAX_FIRE_QUADS * 6 * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipelines,
            sheets,
            edge_template,
            filler_template,
            frame_buf,
            sprite_vb,
            sprite_ib,
            particles: Vec::with_capacity(512),
            point_lights: Vec::with_capacity(16),
            cpu_verts: Vec::with_capacity(2048),
            cpu_indices: Vec::with_capacity(3072),
            batches: Vec::with_capacity(FIRE_SHEET_COUNT),
            prepared_frame_bg: None,
        }
    }

    /// Dynamic fire glow point lights emitted this frame for `shadows_gpu`.
    #[must_use]
    pub fn dynamic_point_lights(&self) -> &[DynamicPointLight] {
        &self.point_lights
    }

    /// Generated fire particles for the current frame.
    #[must_use]
    pub fn particles(&self) -> &[FireParticle] {
        &self.particles
    }

    /// Rebuilds all active molotov/incendiary fire sheets, wall-climbing flames, glowing perimeter
    /// ember outlines, CT/T ignition bursts, smoke attenuation, and dynamic fire point lights.
    pub fn update(
        &mut self,
        fires: &[GroundFireInput],
        bvh: Option<&WorldCollisionBvh>,
        smoke: Option<&VolumetricSmokeSystem>,
        time_sec: f32,
    ) {
        self.particles.clear();
        self.point_lights.clear();

        for fire in fires {
            let fade = fire_lifecycle_fade(fire.age_sec, fire.duration_sec) * fire.alpha.clamp(0.0, 1.0);
            if fade <= 0.01 {
                continue;
            }

            let origin_world = project_to_ground(source_to_world(fire.origin_source), bvh);
            let is_ct = fire.kind == FireKind::Incendiary;

            // 1) Resolve flame site positions (recorded demo sites, SNAP template sites, or golden-angle fallback).
            let raw_sites = self.resolve_flame_sites(fire, origin_world, bvh);
            if raw_sites.is_empty() {
                continue;
            }

            // 2) CT blue-white vs T warm-orange initial ignition burst & fuel spray (0.0..0.85s).
            if fire.age_sec >= 0.0 && fire.age_sec < 0.85 {
                self.emit_ignition_burst(fire, origin_world, smoke, fade);
            }

            // 3) Evaluate per-site smoke proximity attenuation & emit dancing flame tongues + wall climbing.
            let mut centroid = Vec3::ZERO;
            let mut active_weight = 0.0_f32;
            let mut surviving_sites: Vec<(Vec3, f32)> = Vec::with_capacity(raw_sites.len());

            for (idx, &site_pos) in raw_sites.iter().enumerate() {
                let smoke_dens = smoke.map_or(0.0, |s| s.density_at_world(site_pos + Vec3::Y * 14.0));
                // Smoke extinguishes/dims nearby fire cells cleanly.
                let smoke_atten = (1.0 - smoke_dens * 1.35).clamp(0.0, 1.0);
                let cell_strength = fade * smoke_atten;
                if cell_strength <= 0.03 {
                    continue;
                }

                surviving_sites.push((site_pos, cell_strength));
                centroid += site_pos * cell_strength;
                active_weight += cell_strength;

                let seed = mix_seed(fire.id, idx as u32);
                self.emit_flame_cell(site_pos, is_ct, fire.age_sec, time_sec, cell_strength, seed);

                // Wall & stair climbing: probe horizontal directions for vertical faces near this flame.
                if let Some(bvh) = bvh {
                    self.emit_wall_climb_flames(
                        site_pos,
                        bvh,
                        is_ct,
                        time_sec,
                        cell_strength,
                        seed ^ 0xC11B,
                    );
                }
            }

            // 4) Exposed perimeter glowing ground ember outline.
            self.emit_perimeter_outline(&surviving_sites, is_ct, time_sec, fire.id);

            // 5) Dynamic flickering point light for `shadows_gpu`.
            if active_weight > 0.05 {
                let center = centroid / active_weight + Vec3::Y * 22.0;
                let flicker = 0.88
                    + 0.12 * (time_sec * 11.3 + (fire.id as f32) * 1.7).sin()
                    + 0.06 * (time_sec * 23.7 + (fire.id as f32) * 0.9).cos();
                let ignition_boost = 1.0 + 0.9 * (1.0 - smoothstep(0.0, 0.55, fire.age_sec));
                let color = if is_ct && fire.age_sec < 0.55 {
                    // CT incendiary starts with a crisp pale blue-white thermal flash, settling to warm gold-orange.
                    let blend = smoothstep(0.05, 0.55, fire.age_sec);
                    [
                        0.68 + 0.32 * blend,
                        0.82 - 0.32 * blend,
                        1.00 - 0.82 * blend,
                    ]
                } else if is_ct {
                    [1.0, 0.54, 0.22]
                } else {
                    [1.0, 0.40, 0.10]
                };
                let spread_r = (140.0 + (surviving_sites.len() as f32 * 8.0).min(140.0)).min(280.0);
                self.point_lights.push(DynamicPointLight {
                    center_world: center,
                    color,
                    radius: spread_r,
                    intensity: (3.2 * flicker * ignition_boost * (active_weight / 4.0).clamp(0.35, 1.4)),
                });
            }
        }
    }

    fn resolve_flame_sites(
        &self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        bvh: Option<&WorldCollisionBvh>,
    ) -> Vec<Vec3> {
        if !fire.flames_source.is_empty() {
            return fire
                .flames_source
                .iter()
                .map(|&p| project_to_ground(source_to_world(p), bvh))
                .collect();
        }

        // If SNAP templates are loaded from CS2 VPK, sample a bounded spread from `fire_edge` + `fire_filler`.
        if let Some(edge) = &self.edge_template
            && !edge.positions.is_empty()
        {
            let mut sites = Vec::new();
            let step = (edge.positions.len() / 12).max(1);
            let rot = hash01(fire.id as u32) * std::f32::consts::TAU;
            let (s, c) = rot.sin_cos();
            let scale = (fire.radius / 140.0).clamp(0.5, 1.5);
            for p in edge.positions.iter().step_by(step).take(14) {
                let rx = (p[0] * c - p[1] * s) * scale;
                let ry = (p[0] * s + p[1] * c) * scale;
                let world_p = origin_world + Vec3::new(rx, p[2] * scale, -ry);
                sites.push(project_to_ground(world_p, bvh));
            }
            if let Some(filler) = &self.filler_template {
                let fstep = (filler.positions.len() / 6).max(1);
                for p in filler.positions.iter().step_by(fstep).take(6) {
                    let rx = (p[0] * c - p[1] * s) * scale;
                    let ry = (p[0] * s + p[1] * c) * scale;
                    let world_p = origin_world + Vec3::new(rx, p[2] * scale, -ry);
                    sites.push(project_to_ground(world_p, bvh));
                }
            }
            if !sites.is_empty() {
                return sites;
            }
        }

        // Deterministic golden-angle spread matching CS2 fallback flame layout.
        let mut sites = Vec::with_capacity(FALLBACK_FLAME_COUNT);
        let base_turn = hash01(fire.id as u32) * std::f32::consts::TAU;
        let max_r = fire.radius.clamp(60.0, 200.0) * 0.8;
        let spread = smoothstep(0.0, 0.65, fire.age_sec).max(0.25);
        for i in 0..FALLBACK_FLAME_COUNT {
            let frac = i as f32 / FALLBACK_FLAME_COUNT as f32;
            let r = max_r * frac.sqrt() * spread;
            let ang = base_turn + i as f32 * 2.399_963_2;
            let p = origin_world + Vec3::new(ang.cos() * r, 0.0, ang.sin() * r);
            sites.push(project_to_ground(p, bvh));
        }
        sites
    }

    fn emit_ignition_burst(
        &mut self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        smoke: Option<&VolumetricSmokeSystem>,
        fade: f32,
    ) {
        let smoke_dens = smoke.map_or(0.0, |s| s.density_at_world(origin_world + Vec3::Y * 14.0));
        let atten = fade * (1.0 - smoke_dens * 1.4).clamp(0.0, 1.0);
        if atten <= 0.02 {
            return;
        }
        let t = (fire.age_sec / 0.85).clamp(0.0, 1.0);
        let burst_fade = (1.0 - smoothstep(0.15, 0.95, t)) * atten;

        match fire.kind {
            FireKind::Incendiary => {
                // CT Incendiary: bright blue-white high-temperature burst + pressurized fuel spray!
                self.particles.push(FireParticle {
                    pos_world: origin_world + Vec3::Y * (14.0 + 34.0 * t),
                    width: 28.0 + 36.0 * t,
                    height: 36.0 + 54.0 * t,
                    roll_rad: (hash01(fire.id as u32) - 0.5) * 0.6,
                    color: [1.55, 2.35, 3.60, burst_fade * 0.95],
                    sheet: FireSheetId::CtIgnitionBurst,
                    frame_t: t,
                    ground_aligned: false,
                    wall_normal: None,
                });
                for i in 0..6u32 {
                    let s = mix_seed(fire.id, 700 + i);
                    let ang = (i as f32 / 6.0) * std::f32::consts::TAU + hash01(s) * 0.4;
                    let dist = (14.0 + 68.0 * t) * (0.7 + 0.5 * hash01(s ^ 3));
                    let lift = (10.0 + 36.0 * t) * (1.0 - 0.55 * t);
                    self.particles.push(FireParticle {
                        pos_world: origin_world + Vec3::new(ang.cos() * dist, lift, ang.sin() * dist),
                        width: 14.0 + 18.0 * t,
                        height: 22.0 + 26.0 * t,
                        roll_rad: (hash01(s ^ 5) - 0.5) * 1.0,
                        color: [1.35, 2.05, 3.20, burst_fade * 0.82],
                        sheet: FireSheetId::IncendiaryGas,
                        frame_t: (t + hash01(s ^ 7) * 0.25).fract(),
                        ground_aligned: false,
                        wall_normal: None,
                    });
                }
            }
            FireKind::Molotov => {
                // T Molotov: warm deep amber-orange shattering bottle fireball & fuel splash!
                self.particles.push(FireParticle {
                    pos_world: origin_world + Vec3::Y * (12.0 + 28.0 * t),
                    width: 26.0 + 42.0 * t,
                    height: 30.0 + 44.0 * t,
                    roll_rad: (hash01(fire.id as u32) - 0.5) * 0.8,
                    color: [3.20, 1.25, 0.22, burst_fade * 0.92],
                    sheet: FireSheetId::MolotovCenter,
                    frame_t: t,
                    ground_aligned: false,
                    wall_normal: None,
                });
                for i in 0..6u32 {
                    let s = mix_seed(fire.id, 800 + i);
                    let ang = (i as f32 / 6.0) * std::f32::consts::TAU + hash01(s) * 0.5;
                    let dist = (12.0 + 62.0 * t) * (0.65 + 0.55 * hash01(s ^ 3));
                    let lift = (8.0 + 22.0 * t) * (1.0 - 0.6 * t);
                    self.particles.push(FireParticle {
                        pos_world: origin_world + Vec3::new(ang.cos() * dist, lift, ang.sin() * dist),
                        width: 16.0 + 16.0 * t,
                        height: 20.0 + 20.0 * t,
                        roll_rad: (hash01(s ^ 5) - 0.5) * 1.2,
                        color: [2.85, 0.95, 0.16, burst_fade * 0.80],
                        sheet: FireSheetId::MainFire,
                        frame_t: (t + hash01(s ^ 7) * 0.3).fract(),
                        ground_aligned: false,
                        wall_normal: None,
                    });
                }
            }
        }
    }

    fn emit_flame_cell(
        &mut self,
        site_pos: Vec3,
        is_ct: bool,
        age_sec: f32,
        time_sec: f32,
        strength: f32,
        seed: u32,
    ) {
        let kindle = 0.35 + 0.65 * smoothstep(0.0, 0.42, age_sec);
        let phase = hash01(seed);
        let cycle = (time_sec * 1.35 + phase).fract();
        let sway = (time_sec * 4.2 + phase * std::f32::consts::TAU).sin() * 3.5;

        // Tall central dancing tongue.
        let h_main = (24.0 + 14.0 * hash01(seed ^ 0x0B)) * kindle;
        let w_main = (15.0 + 8.0 * hash01(seed ^ 0x0D)) * kindle;
        let main_color = if is_ct {
            let cool = (1.0 - smoothstep(0.0, 1.4, age_sec)) * 0.55;
            [
                2.55 - 0.65 * cool,
                1.48 + 0.62 * cool,
                0.55 + 1.85 * cool,
                strength * 0.88,
            ]
        } else {
            [2.75, 1.12, 0.24, strength * 0.88]
        };
        self.particles.push(FireParticle {
            pos_world: site_pos + Vec3::new(sway * 0.4, h_main * 0.48, sway * 0.2),
            width: w_main,
            height: h_main,
            roll_rad: (hash01(seed ^ 0x11) - 0.5) * 0.35,
            color: main_color,
            sheet: if is_ct {
                FireSheetId::IncendiaryGas
            } else {
                FireSheetId::MolotovCenter
            },
            frame_t: cycle,
            ground_aligned: false,
            wall_normal: None,
        });

        // Two smaller surrounding flickering flame tongues.
        for sub in 0..2u32 {
            let s = seed.wrapping_add(37 + sub * 53);
            let ang = hash01(s) * std::f32::consts::TAU;
            let rad = 6.0 + hash01(s ^ 3) * 11.0;
            let h = (14.0 + 11.0 * hash01(s ^ 5)) * kindle;
            let w = (11.0 + 6.0 * hash01(s ^ 7)) * kindle;
            let t = (time_sec * (1.55 + 0.3 * sub as f32) + hash01(s ^ 9)).fract();
            let col = if is_ct {
                [2.35, 1.32, 0.48, strength * 0.72]
            } else {
                [2.50, 0.94, 0.18, strength * 0.72]
            };
            self.particles.push(FireParticle {
                pos_world: site_pos + Vec3::new(ang.cos() * rad, h * 0.44, ang.sin() * rad),
                width: w,
                height: h,
                roll_rad: (hash01(s ^ 0x0B) - 0.5) * 0.5,
                color: col,
                sheet: FireSheetId::MainFire,
                frame_t: t,
                ground_aligned: false,
                wall_normal: None,
            });
        }
    }

    /// Probes horizontal rays around a ground flame cell to detect adjacent walls or stair risers
    /// and emits vertical climbing flames hugging the obstacle!
    fn emit_wall_climb_flames(
        &mut self,
        site_pos: Vec3,
        bvh: &WorldCollisionBvh,
        is_ct: bool,
        time_sec: f32,
        strength: f32,
        seed: u32,
    ) {
        let probe_origin = site_pos + Vec3::Y * 10.0;
        let mut emitted = 0usize;
        for ray_i in 0..CLIMB_PROBE_RAYS {
            if emitted >= 2 {
                break;
            }
            let ang = (ray_i as f32 / CLIMB_PROBE_RAYS as f32) * std::f32::consts::TAU;
            let dir = Vec3::new(ang.cos(), 0.0, ang.sin());
            let Some(hit) = bvh.raycast(probe_origin, dir, CLIMB_REACH) else {
                continue;
            };
            // Climb steep walls or stair risers (`|normal.y| < 0.45`).
            if hit.normal.y.abs() > 0.45 {
                continue;
            }
            let s = seed.wrapping_add(ray_i as u32 * 41);
            let proximity = (1.0 - hit.t / CLIMB_REACH).clamp(0.2, 1.0);
            let climb_h = 26.0 + 22.0 * proximity;
            let climb_w = 12.0 + 8.0 * proximity;
            let t = (time_sec * 1.65 + hash01(s)).fract();
            let col = if is_ct {
                [2.20, 1.45, 0.65, strength * proximity * 0.78]
            } else {
                [2.45, 0.98, 0.20, strength * proximity * 0.78]
            };
            self.particles.push(FireParticle {
                pos_world: hit.point + hit.normal * 2.5 + Vec3::Y * (climb_h * 0.42),
                width: climb_w,
                height: climb_h,
                roll_rad: 0.0,
                color: col,
                sheet: if is_ct {
                    FireSheetId::IncendiaryOutline
                } else {
                    FireSheetId::MolotovOutline
                },
                frame_t: t,
                ground_aligned: false,
                wall_normal: Some(hit.normal),
            });
            emitted += 1;
        }
    }

    /// Reconstructs the exposed outer perimeter of active flame footprints (6-sector check) and
    /// places glowing ground ember sheets along the burning rim!
    fn emit_perimeter_outline(
        &mut self,
        sites: &[(Vec3, f32)],
        is_ct: bool,
        time_sec: f32,
        fire_id: u64,
    ) {
        let diam_sq = (2.0 * OUTLINE_RADIUS) * (2.0 * OUTLINE_RADIUS);
        for (i, &(pos, strength)) in sites.iter().enumerate() {
            let mut covered_mask = 0u8;
            for (j, &(other, _)) in sites.iter().enumerate() {
                if i == j || (other.y - pos.y).abs() > 14.0 {
                    continue;
                }
                let dx = other.x - pos.x;
                let dz = other.z - pos.z;
                let dist_sq = dx * dx + dz * dz;
                if dist_sq > diam_sq || dist_sq < 1e-4 {
                    continue;
                }
                for s in 0..OUTLINE_SECTORS {
                    let ang = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                    let sx = OUTLINE_RADIUS * ang.cos();
                    let sz = OUTLINE_RADIUS * ang.sin();
                    if 2.0 * (dx * sx + dz * sz) >= dist_sq {
                        covered_mask |= 1u8 << s;
                    }
                }
            }
            let pulse = 0.85 + 0.15 * (time_sec * 1.7 * std::f32::consts::TAU + i as f32).sin();
            for s in 0..OUTLINE_SECTORS {
                if (covered_mask & (1u8 << s)) != 0 {
                    continue;
                }
                let ang = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                let rim_pos = pos
                    + Vec3::new(
                        OUTLINE_RADIUS * 0.72 * ang.cos(),
                        1.5,
                        OUTLINE_RADIUS * 0.72 * ang.sin(),
                    );
                let seed = mix_seed(fire_id, (i * 16 + s) as u32);
                let col = if is_ct {
                    [1.75, 1.05, 0.42, strength * pulse * 0.56]
                } else {
                    [2.10, 0.68, 0.14, strength * pulse * 0.58]
                };
                self.particles.push(FireParticle {
                    pos_world: rim_pos,
                    width: 22.0,
                    height: 22.0,
                    roll_rad: ang,
                    color: col,
                    sheet: if is_ct {
                        FireSheetId::IncendiaryOutline
                    } else {
                        FireSheetId::MolotovOutline
                    },
                    frame_t: (time_sec * 0.85 + hash01(seed)).fract(),
                    ground_aligned: true,
                    wall_normal: None,
                });
            }
        }
    }

    /// Packs all fire particles into GPU vertex/index buffers for `fx_particles.wgsl`.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &FxRenderParams,
        scene_depth_view: Option<&wgpu::TextureView>,
    ) {
        let u = FxFrameUniforms {
            view_proj: params.view_proj.to_cols_array_2d(),
            eye_pos: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.time_sec,
            ],
            sun_dir: [
                params.sun_dir.x,
                params.sun_dir.y,
                params.sun_dir.z,
                params.z_near,
            ],
            sun_color: [
                params.sun_color.x,
                params.sun_color.y,
                params.sun_color.z,
                params.z_far,
            ],
            sky_color: [
                params.sky_color.x,
                params.sky_color.y,
                params.sky_color.z,
                params.viewport_width as f32,
            ],
            ground_color: [
                params.ground_color.x,
                params.ground_color.y,
                params.ground_color.z,
                params.viewport_height as f32,
            ],
            clip_plane: params.clip_plane,
            flags: [
                if params.soft_depth_enabled && scene_depth_view.is_some() {
                    1.0
                } else {
                    0.0
                },
                0.0,
                0.0,
                0.0,
            ],
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&u));
        self.prepared_frame_bg = Some(self.pipelines.create_frame_bind_group(
            device,
            &self.frame_buf,
            scene_depth_view,
        ));

        self.cpu_verts.clear();
        self.cpu_indices.clear();
        self.batches.clear();

        for sheet_idx in 0..FIRE_SHEET_COUNT {
            let idx_start = self.cpu_indices.len() as u32;
            for p in &self.particles {
                if (p.sheet as usize) != sheet_idx {
                    continue;
                }
                if self.cpu_indices.len() / 6 >= MAX_FIRE_QUADS {
                    break;
                }
                let uv = self.sheets[sheet_idx].uv_at(p.frame_t);
                let vp = [12.0, 0.0, 0.0, 0.0];
                if p.ground_aligned {
                    let (s, c) = p.roll_rad.sin_cos();
                    let rx = Vec3::new(c, 0.0, s) * (p.width * 0.5);
                    let rz = Vec3::new(-s, 0.0, c) * (p.height * 0.5);
                    append_oriented_quad(
                        &mut self.cpu_verts,
                        &mut self.cpu_indices,
                        p.pos_world,
                        rx,
                        rz,
                        uv,
                        p.color,
                        [0.0, 0.0, 0.0, 0.0],
                    );
                } else if let Some(wn) = p.wall_normal {
                    // Wall-climbing flame ribbon aligned flush to the wall face.
                    let right = Vec3::Y.cross(wn).normalize_or_zero();
                    let right = if right.length_squared() > 0.25 {
                        right
                    } else {
                        params.camera_right
                    };
                    append_oriented_quad(
                        &mut self.cpu_verts,
                        &mut self.cpu_indices,
                        p.pos_world,
                        right * (p.width * 0.5),
                        Vec3::Y * (p.height * 0.5),
                        uv,
                        p.color,
                        vp,
                    );
                } else {
                    // Cylindrical vertical billboard (faces camera horizontally, stands upright!).
                    let to_cam = Vec3::new(
                        params.eye_pos.x - p.pos_world.x,
                        0.0,
                        params.eye_pos.z - p.pos_world.z,
                    )
                    .normalize_or_zero();
                    let right = if to_cam.length_squared() > 0.25 {
                        Vec3::Y.cross(to_cam).normalize()
                    } else {
                        params.camera_right
                    };
                    append_billboard_quad(
                        &mut self.cpu_verts,
                        &mut self.cpu_indices,
                        p.pos_world,
                        right,
                        Vec3::Y,
                        p.width * 0.5,
                        p.height * 0.5,
                        p.roll_rad,
                        uv,
                        p.color,
                        vp,
                    );
                }
            }
            let idx_count = self.cpu_indices.len() as u32 - idx_start;
            if idx_count > 0 {
                self.batches.push(FireBatch {
                    sheet_idx,
                    index_start: idx_start,
                    index_count: idx_count,
                });
            }
        }

        if !self.cpu_verts.is_empty() {
            queue.write_buffer(&self.sprite_vb, 0, bytemuck::cast_slice(&self.cpu_verts));
            queue.write_buffer(&self.sprite_ib, 0, bytemuck::cast_slice(&self.cpu_indices));
        }
    }

    /// Renders all molotov & incendiary fire sheets via `fx_particles.wgsl` additive pipeline.
    pub fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        if self.batches.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipelines.sprite_additive);
        pass.set_bind_group(0, frame_bg, &[]);
        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
        for batch in &self.batches {
            pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
            pass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }
}

fn project_to_ground(pos: Vec3, bvh: Option<&WorldCollisionBvh>) -> Vec3 {
    let Some(bvh) = bvh else {
        return pos;
    };
    bvh.ground_below(pos, 18.0, 96.0)
        .map_or(pos, |hit| hit.point + Vec3::Y * 0.5)
}

fn fire_lifecycle_fade(age_sec: f32, duration_sec: f32) -> f32 {
    if age_sec < 0.0 || duration_sec <= 0.0 || age_sec >= duration_sec {
        return 0.0;
    }
    let ramp = smoothstep(0.0, 0.25, age_sec);
    let fade_start = (duration_sec - 1.1).max(0.4);
    let tail = 1.0 - smoothstep(fade_start, duration_sec, age_sec);
    (ramp * tail).clamp(0.0, 1.0)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix_seed(id: u64, salt: u32) -> u32 {
    (id as u32)
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(salt.wrapping_mul(0x85EB_CA6B))
}

fn hash01(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decals_gpu::{CollisionTriangle, SurfaceMaterialKind},
        pipelines::{DEPTH_FORMAT, HDR_FORMAT},
        smoke_gpu::{SmokeCloudInput, SmokeTeam},
    };

    fn floor_and_wall_bvh() -> WorldCollisionBvh {
        WorldCollisionBvh::from_triangles(vec![
            CollisionTriangle::new(
                Vec3::new(-300.0, 0.0, -300.0),
                Vec3::new(-300.0, 0.0, 300.0),
                Vec3::new(300.0, 0.0, 300.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-300.0, 0.0, -300.0),
                Vec3::new(300.0, 0.0, 300.0),
                Vec3::new(300.0, 0.0, -300.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            // Adjacent wall at z = -22 so fire climbs it!
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -22.0),
                Vec3::new(200.0, 0.0, -22.0),
                Vec3::new(200.0, 120.0, -22.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -22.0),
                Vec3::new(200.0, 120.0, -22.0),
                Vec3::new(-200.0, 120.0, -22.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
        ])
    }

    #[test]
    fn molotov_vs_incendiary_wall_climbing_smoke_extinguish_and_vulkan_render() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let bvh = floor_and_wall_bvh();
        let mut fire_sys = GroundFireSystem::new_procedural(&gpu, 1);

        // 1) CT Incendiary at t=0.15s produces blue-white ignition burst & blue-tinted point light.
        let ct_fire = GroundFireInput::new(1, FireKind::Incendiary, [0.0, 0.0, 4.0], 0.15);
        fire_sys.update(&[ct_fire], Some(&bvh), None, 0.15);

        let ct_burst = fire_sys
            .particles()
            .iter()
            .find(|p| p.sheet == FireSheetId::CtIgnitionBurst)
            .expect("CT incendiary should emit CtIgnitionBurst sheet");
        assert!(
            ct_burst.color[2] > ct_burst.color[0],
            "CT ignition burst should be blue-white: {:?}",
            ct_burst.color
        );
        let has_climb = fire_sys.particles().iter().any(|p| p.wall_normal.is_some());
        assert!(has_climb, "fire near wall at z=-22 should emit climbing wall flames");
        let has_outline = fire_sys.particles().iter().any(|p| p.ground_aligned);
        assert!(has_outline, "fire should emit glowing perimeter ember outlines");
        let ct_light = fire_sys.dynamic_point_lights()[0];
        assert!(ct_light.color[2] > 0.5, "fresh CT fire light should carry blue-white component");

        // 2) T Molotov at t=0.15s produces warm-orange flames & warm-orange light (no CT burst).
        let t_fire = GroundFireInput::new(2, FireKind::Molotov, [0.0, 0.0, 4.0], 0.15);
        fire_sys.update(std::slice::from_ref(&t_fire), Some(&bvh), None, 0.15);
        assert!(
            !fire_sys
                .particles()
                .iter()
                .any(|p| p.sheet == FireSheetId::CtIgnitionBurst)
        );
        let t_light = fire_sys.dynamic_point_lights()[0];
        assert!(
            t_light.color[0] > t_light.color[2] * 3.0,
            "T molotov light should be warm orange: {:?}",
            t_light.color
        );
        let unsmoked_count = fire_sys.particles().len();

        // 3) Smoke cloud directly over the fire attenuates/extinguishes flames!
        let mut smoke_sys = VolumetricSmokeSystem::new_procedural(&gpu);
        smoke_sys.update_clouds(
            &gpu.queue,
            &[SmokeCloudInput::procedural(10, [0.0, 0.0, 0.0], 3.0, SmokeTeam::Ct)],
        );
        fire_sys.update(&[t_fire], Some(&bvh), Some(&smoke_sys), 0.15);
        assert!(
            fire_sys.particles().len() < unsmoked_count / 2,
            "active smoke should extinguish/attenuate ground fire: before={unsmoked_count} after={}",
            fire_sys.particles().len()
        );

        // 4) Render ground fire onto headless Vulkan HDR target using `fx_particles.wgsl`.
        let ct_render = GroundFireInput::new(3, FireKind::Incendiary, [0.0, 0.0, 4.0], 1.2);
        fire_sys.update(&[ct_render], Some(&bvh), None, 1.2);
        let (w, h) = (128u32, 128u32);
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fire-hdr"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fire-depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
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

        let eye = Vec3::new(0.0, 75.0, 180.0);
        let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 15.0, 0.0), Vec3::Y);
        let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 2.0, 2000.0);
        fire_sys.prepare(
            &gpu.device,
            &gpu.queue,
            &FxRenderParams {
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
                time_sec: 1.2,
                soft_depth_enabled: false,
            },
            None,
        );

        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-fire-enc"),
        });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-fire-pass"),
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
            fire_sys.render(&mut pass);
        }
        gpu.queue.submit(Some(enc.finish()));
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    }
}
