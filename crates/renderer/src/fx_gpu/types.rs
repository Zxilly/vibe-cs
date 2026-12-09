use glam::{Mat4, Quat, Vec3};

use crate::decals_gpu::SurfaceMaterialKind;

pub(super) const MAX_SPRITE_QUADS: usize = 4096;
pub(super) const MAX_MESH_INSTANCES: usize = 512;
pub(super) const CASING_SIM_HZ: f32 = 60.0;
pub(super) const DEBRIS_SIM_HZ: f32 = 90.0;
pub(super) const MAX_RIBBON_POINTS: usize = 20;

/// Dynamic point light emitted by muzzle flashes, HE/C4 blasts, C4 LED, or ground fires
/// for Wave 3 integration into `shadows_gpu`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicPointLight {
    pub center_world: Vec3,
    pub color: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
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

    pub(super) const fn mesh_color(self) -> [f32; 4] {
        match self {
            Self::Smoke => [0.55, 0.58, 0.56, 1.0],
            Self::HeGrenade => [0.34, 0.42, 0.28, 1.0],
            Self::Flashbang => [0.68, 0.72, 0.76, 1.0],
            Self::Molotov => [0.62, 0.34, 0.14, 1.0],
            Self::Incendiary => [0.35, 0.45, 0.58, 1.0],
            Self::Decoy => [0.46, 0.46, 0.52, 1.0],
        }
    }
}

/// Weapon firing event anchored to world-space MDAT muzzle transform.
#[derive(Debug, Clone)]
pub struct FireEvent {
    pub weapon: String,
    pub muzzle_pos_world: Vec3,
    pub muzzle_forward: Vec3,
    pub muzzle_right: Vec3,
    pub muzzle_up: Vec3,
    pub suppressed: bool,
    pub is_sniper: bool,
    pub is_pistol: bool,
    pub is_bolt_action: bool,
    pub seed: u32,
    /// World transform of the held weapon's `weapon_eject` / `shell_eject` attachment.
    pub eject_attachment_world: Option<Mat4>,
    /// Emits the world-model muzzle point light (off for the POV shooter, who is lit by the
    /// first-person viewmodel `muzzle_flash` light instead).
    pub world_light: bool,
    /// True when the local POV camera belongs to this shooter (uses viewmodel-scaled flash).
    pub is_pov_shooter: bool,
}

/// Active flying bullet tracer evaluated deterministically per frame.
#[derive(Debug, Clone, Copy)]
pub struct TracerInput {
    pub start_world: Vec3,
    pub end_world: Vec3,
    pub age_sec: f32,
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

/// Player hurt event (blood spray, headshot mist, metallic helmet dink).
#[derive(Debug, Clone, Copy)]
pub struct HurtEvent {
    pub victim_pos_world: Vec3,
    pub shot_dir_world: Vec3,
    pub damage: f32,
    pub headshot: bool,
    pub helmet_dink: bool,
    pub seed: u32,
}

/// Player kill event (heavier arterial burst / headshot mist).
#[derive(Debug, Clone, Copy)]
pub struct KillEvent {
    pub victim_pos_world: Vec3,
    pub shot_dir_world: Vec3,
    pub headshot: bool,
    pub seed: u32,
}

/// Grenade detonation event (HE, flashbang, decoy pop, etc.).
#[derive(Debug, Clone, Copy)]
pub struct GrenadeDetonateEvent {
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

/// Active flying grenade tracked across frames for spinning 3D mesh & ribbon trail.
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
    pub fire_events: Vec<FireEvent>,
    pub impact_events: Vec<ImpactEvent>,
    pub hurt_events: Vec<HurtEvent>,
    pub kill_events: Vec<KillEvent>,
    pub grenade_detonates: Vec<GrenadeDetonateEvent>,
    pub mag_drops: Vec<MagDropEvent>,
    pub breakables: Vec<BreakableEvent>,
    pub bomb_events: Vec<BombEvent>,
    pub flying_grenades: Vec<FlyingGrenadeState>,
    pub planted_c4: Option<PlantedC4State>,
    pub tracers: Vec<TracerInput>,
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
    Headshot = 6,
    HeFlare = 7,
    HeLens = 8,
    HeSmoke = 9,
    HeFlame = 10,
    C4Led = 11,
    C4Cookie = 12,
    Procedural = 13,
    Tracer = 14,
    MuzzleAlternate = 15,
}

pub(super) const SHEET_COUNT: usize = 16;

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
    pub(super) roll: f32,
    pub(super) spin: f32,
    pub(super) color: [f32; 4],
    pub(super) sheet: SheetId,
    pub(super) additive: bool,
    pub(super) mode: f32,
    pub(super) lit_factor: f32,
    pub(super) soft_depth: f32,
    pub(super) ground_aligned: bool,
    /// Seed selecting one CS2 sprite-sheet sequence so multi-sequence atlases don't strobe.
    pub(super) seq_seed: u32,
    /// If > 0, renders as a velocity-stretched tapered spark streak of length `vel * velocity_streak`.
    pub(super) velocity_streak: f32,
    /// Optional world-space barrel direction for elongated `muzzleTongue` flash orientation.
    pub(super) barrel_axis: Option<Vec3>,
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
            roll: 0.0,
            spin: 0.0,
            color: [1.0; 4],
            sheet: SheetId::Procedural,
            additive: false,
            mode: 0.0,
            lit_factor: 0.0,
            soft_depth: 0.0,
            ground_aligned: false,
            seq_seed: 0,
            velocity_streak: 0.0,
            barrel_axis: None,
        }
    }
}

/// 60Hz rigid-body shell casing or dropped magazine.
#[derive(Debug, Clone)]
pub struct RigidBodyProp {
    pub pos: Vec3,
    pub vel: Vec3,
    pub rot: Quat,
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
    pub is_mag: bool,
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
}

#[derive(Debug, Clone)]
pub(super) struct GrenadeRibbon {
    pub(super) kind: GrenadeKind,
    pub(super) team_ct: bool,
    pub(super) points: Vec<(Vec3, f32)>,
    pub(super) last_seen_age: f32,
}

pub(super) struct StaticMeshGpu {
    pub(super) vb: wgpu::Buffer,
    pub(super) ib: wgpu::Buffer,
    pub(super) index_count: u32,
}

pub(super) struct DrawBatch {
    pub(super) sheet_idx: usize,
    pub(super) additive: bool,
    pub(super) index_start: u32,
    pub(super) index_count: u32,
}

/// Per-player held-weapon attachment transforms resolved from the weapon model each frame.
#[derive(Debug, Clone, Copy)]
pub struct WeaponAttachmentTransforms {
    pub muzzle: Mat4,
    pub eject: Option<Mat4>,
}
