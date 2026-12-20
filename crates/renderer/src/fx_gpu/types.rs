use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{
    MotionScale, MuzzleLayer, NativeCasingEvent, ParticleCurve, TrailBloomLayer,
};

use crate::decals_gpu::SurfaceMaterialKind;

pub(super) const MAX_SPRITE_QUADS: usize = 4096;
pub(super) const HE_LENS_MODE: f32 = 8.0;
pub(super) const HE_LENS_OFFSET: Vec3 = Vec3::new(0., 10., 0.);
pub(super) const MAX_MESH_INSTANCES: usize = 512;
pub(super) const CASING_SIM_HZ: f32 = 60.0;
/// Source `sv_gravity` for dropped magazines and brass without a VPCF.
pub(super) const CASING_GRAVITY: f32 = 800.0;
pub(super) const DEBRIS_SIM_HZ: f32 = 90.0;

/// Dynamic point light emitted by HE/C4 blasts, C4 LED, or ground fires
/// for Wave 3 integration into `shadows_gpu`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicPointLight {
    pub center_world: Vec3,
    pub color: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
    /// Standard lights use inverse-square distance in metres. Other combat
    /// effects supply an already scaled, soft near-field intensity.
    pub inverse_square: bool,
}

/// Grenade / utility projectile type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrenadeKind {
    Smoke,
    HeGrenade,
    Flashbang,
    Molotov,
    Incendiary,
    Decoy,
}

impl GrenadeKind {
    /// Parses a CS2 utility name string (`"smoke"`, `"hegrenade"`, `"molotov"`, etc.).
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if lower.contains("smoke") {
            Self::Smoke
        } else if lower.contains("he") || lower.contains("frag") {
            Self::HeGrenade
        } else if lower.contains("flash") {
            Self::Flashbang
        } else if lower.contains("molo") {
            Self::Molotov
        } else if lower.contains("inc") {
            Self::Incendiary
        } else {
            Self::Decoy
        }
    }
}

/// Viewmodel sprites share the world projection but keep the weapon's FOV.
/// Both the local axis and the billboard radius must follow the socket.
#[derive(Debug, Clone, Copy)]
pub struct ProjectedMuzzle {
    pub position: Vec3,
    pub axis: Vec3,
    pub radius_scale: f32,
}

/// Live ejection socket paired with the particle marker from the same animation.
#[derive(Debug, Clone, Copy)]
pub struct EjectionPort {
    pub event: NativeCasingEvent,
    pub transform: Mat4,
}

/// Weapon firing event anchored to world-space MDAT muzzle transform.
#[derive(Debug, Clone)]
pub struct FireEvent {
    /// Time elapsed on the demo clock, including fractional ticks on seek.
    pub age_sec: f32,
    /// Emit detached particles and casings once. Attached flashes track the live barrel.
    pub newly_emitted: bool,
    pub weapon_item_def: Option<u32>,
    pub muzzle_pos_world: Vec3,
    /// Projected sprite coordinates only for the current first-person shooter.
    pub pov: Option<ProjectedMuzzle>,
    pub muzzle_forward: Vec3,
    pub muzzle_right: Vec3,
    pub muzzle_up: Vec3,
    pub suppressed: bool,
    pub seed: u32,
    pub eject: Option<EjectionPort>,
}

/// Active flying bullet tracer evaluated deterministically per frame.
#[derive(Debug, Clone, Copy)]
pub struct TracerInput {
    pub start_world: Vec3,
    pub end_world: Vec3,
    /// Distance from the recorded shot origin to a hit pawn. The backstop
    /// and animated muzzle control projection, not the time of contact.
    pub body_distance: Option<f32>,
    /// CP3.x in the weapon graph selects the first-person length and radius.
    pub pov: bool,
    pub age_sec: f32,
    /// Duration of one recorded simulation tick. A body contact inside this
    /// step is coalesced with the opening tracer exposure by RenderTrails.
    pub simulation_step_sec: f32,
    pub weapon_item_def: Option<u32>,
    pub suppressed: bool,
    pub shot_index: Option<u32>,
}

/// Bullet surface impact event.
#[derive(Debug, Clone, Copy)]
pub struct ImpactEvent {
    pub start_world: Vec3,
    pub end_world: Vec3,
    pub normal_world: Vec3,
    pub material: SurfaceMaterialKind,
    pub seed: u32,
}

/// A local hit sampled on the replay clock, independent of one-shot world emitters.
#[derive(Debug, Clone, Copy)]
pub struct ScreenHit {
    pub age_sec: f32,
    pub damage: f32,
    pub(crate) style: crate::scene::ScreenHitStyle,
    pub seed: u32,
}

/// Player hurt event (blood spray or metallic helmet dink).
#[derive(Debug, Clone, Copy)]
pub struct HurtEvent {
    pub victim_pos_world: Vec3,
    pub shot_dir_world: Vec3,
    /// Distance between the impact and the recorded shot origin (CP0 to CP1).
    pub shot_distance: Option<f32>,
    /// Local light sampled once at the impact for the RandomColor tint.
    pub probe_tint: Vec3,
    /// Absolute age of this hit on the current replay presentation.
    pub age_sec: f32,
    pub damage: f32,
    pub helmet_dink: bool,
    pub seed: u32,
}

/// Grenade detonation event (HE, flashbang, decoy pop, etc.).
#[derive(Debug, Clone, Copy)]
pub struct GrenadeDetonateEvent {
    /// Elapsed time from the detonation tick to this presentation.
    pub age_sec: f32,
    pub kind: GrenadeKind,
    pub position_world: Vec3,
    pub team_ct: bool,
    pub seed: u32,
}

/// Magazine drop event (`WPN_DROP_MAG`) spawning a 60Hz bouncing 3D magazine.
#[derive(Debug, Clone)]
pub struct MagDropEvent {
    pub position_world: Vec3,
    pub velocity_world: Vec3,
    pub weapon: String,
    pub seed: u32,
}

/// Breakable dynamic prop shatter event spawning 90Hz debris physics.
#[derive(Debug, Clone, Copy)]
pub struct BreakableEvent {
    pub prop_id: usize,
    pub position_world: Vec3,
    pub half_extents: Vec3,
    pub material: SurfaceMaterialKind,
    pub seed: u32,
}

/// Bomb event type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BombEventKind {
    Planted,
    Exploded,
    Defused,
}

/// C4 bomb event.
#[derive(Debug, Clone, Copy)]
pub struct BombEvent {
    pub kind: BombEventKind,
    pub position_world: Vec3,
    pub seed: u32,
}

/// Active flying grenade tracked for flight effects.
#[derive(Debug, Clone, Copy)]
pub struct FlyingGrenadeState {
    pub id: u64,
    pub kind: GrenadeKind,
    pub position_world: Vec3,
    pub velocity_world: Vec3,
    pub team_ct: bool,
    pub age_sec: f32,
}

/// Planted C4 state driving CS2 accelerating red LED blinks, ground cookie, and detonation.
#[derive(Debug, Clone, Copy)]
pub struct PlantedC4State {
    pub position_world: Vec3,
    pub planted_age_sec: f32,
    pub timer_sec: f32,
    pub detonated_age_sec: Option<f32>,
    pub defused: bool,
}

/// Complete per-frame combat FX input batch.
#[derive(Debug, Clone, Default)]
pub struct CombatFrameInput {
    pub round_index: u32,
    pub tick: f64,
    pub tick_rate: f64,
    /// Output interval for capture, or zero for an instantaneous replay preview.
    pub capture_frame_sec: f32,
    pub fire_events: Vec<FireEvent>,
    pub impact_events: Vec<ImpactEvent>,
    pub hurt_events: Vec<HurtEvent>,
    pub screen_hits: Vec<ScreenHit>,
    pub grenade_detonates: Vec<GrenadeDetonateEvent>,
    pub mag_drops: Vec<MagDropEvent>,
    pub breakables: Vec<BreakableEvent>,
    pub bomb_events: Vec<BombEvent>,
    pub flying_grenades: Vec<FlyingGrenadeState>,
    pub planted_c4: Option<PlantedC4State>,
    pub tracers: Vec<TracerInput>,
    /// FOV-matched world position of the POV player's held Molotov bottle-neck wick (when active).
    pub pov_molotov_wick_world: Option<Vec3>,
}

/// Camera & lighting parameters for rendering FX particles and 3D projectiles/debris.
#[derive(Debug, Clone, Copy)]
pub struct FxRenderParams {
    pub view_proj: Mat4,
    pub eye_pos: Vec3,
    pub camera_right: Vec3,
    pub camera_up: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    pub clip_plane: [f32; 4],
    pub z_near: f32,
    pub z_far: f32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub time_sec: f32,
    pub soft_depth_enabled: bool,
}

// ── Combat FX Simulation Entities ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SheetId {
    MuzzleFire = 0,
    MuzzleFlame = 1,
    MuzzleSmoke = 2,
    ImpactSpark = 3,
    ImpactDust = 4,
    BloodSpray = 5,
    TracerRope = 6,
    HeFlare = 7,
    HeLens = 8,
    HeSmoke = 9,
    HeFlame = 10,
    C4Led = 11,
    C4Cookie = 12,
    FlashSprite = 13,
    Tracer = 14,
    MuzzleAlternate = 15,
    ScreenBlood = 16,
    MuzzleBeam = 17,
    BloodTop = 18,
    BloodCore = 19,
    ScreenGlow = 20,
    BloodTrailLow = 21,
    BloodTrailMed = 22,
    BloodTrailHigh = 23,
    TracerTrail = 24,
    TracerAug = 25,
    TracerMachineGun = 26,
    TracerMachineBloom = 27,
}

pub(super) const SHEET_COUNT: usize = 28;

/// Particle attribute 10 is either ramped in seconds or replaced from normalized age.
#[derive(Debug, Clone)]
pub(super) enum TrailTime {
    Ramp(f32),
    Curve {
        knots: Arc<ParticleCurve>,
        scale: f32,
    },
}

/// C_OP_RenderTrails continues to grow after a flash leaves the muzzle.
#[derive(Debug, Clone)]
pub(super) struct MuzzleTrail {
    pub(super) bloom_layers: Option<Arc<[TrailBloomLayer]>>,
    pub(super) tail_color: [f32; 3],
    pub(super) radius_taper: f32,
    pub(super) time: TrailTime,
    pub(super) time_limits: [f32; 2],
    pub(super) length_fade_in: f32,
    pub(super) max_size: Option<f32>,
}

/// Locked sprites are reconstructed at the weapon each frame. Free
/// particles advance on their simulation clock between shutter openings.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) enum FlashExposure {
    #[default]
    Instant,
    Locked {
        step: f32,
        hold: f32,
    },
    Detached {
        hold: f32,
    },
}

#[derive(Debug, Clone)]
pub(super) struct ActiveParticle {
    pub(super) pos: Vec3,
    pub(super) vel: Vec3,
    pub(super) gravity: f32,
    pub(super) drag: f32,
    pub(super) age: f32,
    pub(super) life: f32,
    pub(super) size_start: f32,
    pub(super) size_end: f32,
    /// Unit-space bias of C_OP_InterpolateRadius. 0.5 is linear.
    pub(super) growth_bias: f32,
    pub(super) roll: f32,
    pub(super) spin: f32,
    pub(super) color: [f32; 4],
    pub(super) sheet: SheetId,
    pub(super) additive: bool,
    pub(super) mode: f32,
    pub(super) lit_factor: f32,
    pub(super) soft_depth: f32,
    pub(super) bloom_ratio: f32,
    pub(super) bloom_lighten: bool,
    /// VPCF renderer is marked `m_bOnlyRenderInEffectsBloomPass`.
    pub(super) bloom_only: bool,
    pub(super) muzzle_layer: Option<MuzzleLayer>,
    pub(super) motion_scale: Option<MotionScale>,
    /// Source alpha remapped to zero by the blood spray renderer.
    pub(super) source_alpha_zero: f32,
    pub(super) fade_out_sec: Option<f32>,
    pub(super) fade_size: Option<[f32; 2]>,
    pub(super) exposure: FlashExposure,
    /// Initial normalized frame and C_OP_RampScalarLinearSimple rate per second.
    pub(super) manual_frame: Option<[f32; 2]>,
    /// Unit-space bias of the normalized-age frame lookup.
    pub(super) frame_bias: f32,
    pub(super) ground_aligned: bool,
    /// Seed selecting one CS2 sprite-sheet sequence so multi-sequence atlases don't strobe.
    pub(super) seq_seed: u32,
    /// If > 0, renders as a velocity-stretched tapered spark streak of length `vel * velocity_streak`.
    pub(super) velocity_streak: f32,
    /// C_OP_RenderTrails can use the initial impact plus a falling offset
    /// (attribute 17) instead of extrapolating from the current velocity.
    pub(super) ribbon_tail: Option<Vec3>,
    pub(super) muzzle_trail: Option<MuzzleTrail>,
    /// Optional world-space barrel direction for elongated `muzzleTongue` flash orientation.
    pub(super) barrel_axis: Option<Vec3>,
    /// True for POV viewmodel muzzle flash particles drawn after smoke, behind the weapon.
    pub(super) pov_overlay: bool,
}

impl Default for ActiveParticle {
    fn default() -> Self {
        Self {
            pos: Vec3::ZERO,
            vel: Vec3::ZERO,
            gravity: 0.0,
            drag: 0.0,
            age: 0.0,
            life: 0.1,
            size_start: 1.0,
            size_end: 1.0,
            growth_bias: 0.5,
            roll: 0.0,
            spin: 0.0,
            color: [1.0; 4],
            sheet: SheetId::HeFlare,
            additive: false,
            mode: 0.0,
            lit_factor: 0.0,
            soft_depth: 0.0,
            bloom_ratio: 0.0,
            bloom_lighten: false,
            bloom_only: false,
            muzzle_layer: None,
            motion_scale: None,
            source_alpha_zero: 0.0,
            fade_out_sec: None,
            fade_size: None,
            exposure: FlashExposure::Instant,
            manual_frame: None,
            frame_bias: 0.5,
            ground_aligned: false,
            seq_seed: 0,
            velocity_streak: 0.0,
            ribbon_tail: None,
            muzzle_trail: None,
            barrel_axis: None,
            pov_overlay: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CasingPose {
    pub model: usize,
    pub yaw: f32,
}

/// 60Hz rigid-body shell casing or dropped magazine.
#[derive(Debug, Clone)]
pub struct RigidBodyProp {
    /// Presented pose, including motion since the last physics boundary.
    pub pos: Vec3,
    pub vel: Vec3,
    pub gravity: f32,
    pub drag: f32,
    /// Simulated orientation. For brass, +Y tracks the particle normal.
    pub rot: Quat,
    /// Last fixed pose while pos/rot are interpolated for presentation.
    pub(super) fixed_pose: Option<(Vec3, Quat)>,
    pub ang_vel: Vec3,
    pub radius: f32,
    pub scale: Vec3,
    pub age: f32,
    pub life: f32,
    pub bounces: u32,
    pub settled: bool,
    pub color: [f32; 4],
    pub metalness: f32,
    pub roughness: f32,
    /// Model and local yaw in radians for brass. Magazines use the body pose directly.
    pub casing: Option<CasingPose>,
}

/// 90Hz breakable prop debris shard.
#[derive(Debug, Clone)]
pub struct DebrisShard {
    pub pos: Vec3,
    pub vel: Vec3,
    pub rot: Quat,
    pub ang_vel: Vec3,
    pub scale: Vec3,
    pub age: f32,
    pub life: f32,
    pub bounces: u32,
    pub color: [f32; 4],
    pub metalness: f32,
    pub roughness: f32,
    /// Downward renderer-Y acceleration (u/s^2): world `sv_gravity` for prop shards, or the
    /// authored `C_OP_BasicMovement::m_Gravity` for `.vpcf_c`-driven debris (HE brief debris).
    pub gravity: f32,
}

pub(super) struct StaticMeshGpu {
    pub(super) vb: wgpu::Buffer,
    pub(super) ib: wgpu::Buffer,
    pub(super) index_count: u32,
    pub(super) material: Option<(wgpu::BindGroup, f32)>,
    pub(super) radius: f32,
    pub(super) instances: Vec<super::pipeline::FxMeshInstance>,
}

pub(super) struct DrawBatch {
    pub(super) sheet_idx: usize,
    pub(super) additive: bool,
    pub(super) pov_overlay: bool,
    pub(super) index_start: u32,
    pub(super) index_count: u32,
}

/// Per-player held-weapon attachment transforms resolved from the weapon model each frame.
#[derive(Debug, Clone, Copy)]
pub struct WeaponAttachmentTransforms {
    pub muzzle: Mat4,
    pub eject: Option<EjectionPort>,
}
