use super::animation::{FireFrame, FireSequence};
use glam::Vec3;

pub(super) const MAX_FIRE_QUADS: usize = 4096;
pub(super) const MAX_ACTIVE_FIRE_FIELDS: usize = 8;
pub(super) const INFERNO_MAX_SITES: usize = 64;
pub(super) const FALLBACK_FLAME_COUNT: usize = 11;
// fire_edge's sampled arcs have a median step of about 5 units. The
// incendiary parent emitter retains half the samples at the base LOD.
pub(super) const OUTLINE_SECTORS: usize = 32;
pub(super) const OUTLINE_RADIUS: f32 = 60.0;
pub(super) const CLIMB_PROBE_RAYS: usize = 24;
pub(super) const CLIMB_REACH: f32 = 36.0;
pub(super) const FIRE_MOTION_STEP: f32 = 1.0 / 64.0;
pub(super) const DAMPING_REF_HZ: f32 = 30.0;
pub(super) const GOLDEN_STEP: f32 = 0.618_034;

pub(super) const FIRE_SHEET_COUNT: usize = 9;

pub(super) const FIRE_ANIMATION_CURVE: &[(f32, f32, f32)] =
    &[(0.0, 0.0, 1.239_467), (0.999_57, 1.0, 0.582_248)];
pub(super) const FIRE_RADIUS_END_CURVE: &[(f32, f32, f32)] = &[
    (6.0, 1.0, -0.195_962),
    (6.420_981, 0.917_504, -0.545_001),
    (7.100_21, 0.400_384, -0.454_399),
    (8.0, 0.2, -0.222_701),
];
pub(super) const MOLOTOV_ORIGIN_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 0.888_32),
    (0.291_066, 0.258_56, 1.085_867),
    (1.0, 1.0, 0.245_378),
];
pub(super) const MOLOTOV_GAS_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 1.583_555),
    (0.321_454, 0.509_04, 1.085_867),
    (1.0, 1.0, 1.394_114),
];
pub(super) const IGNITION_BURST_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 1.224_773),
    (0.277_08, 0.339_36, 1.072_186),
    (1.0, 1.0, 0.687_732),
];
pub(super) const IGNITION_SPRAY_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 2.210_431),
    (0.185_194, 0.409_36, 1.346_163),
    (0.996_572, 0.971_84, 0.385_362),
];

/// Fire team/grenade variant controlling CT vs T color & ignition profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireKind {
    /// Terrorist glass bottle molotov: warm amber-orange core + iconic blackbody-red rim.
    Molotov,
    /// Counter-Terrorist incendiary: bright ignition burst + teal-cyan core & cyan rim.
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
    /// Last incoming velocity in Source coordinates, when the flight was recorded.
    pub impact_velocity: Option<[f32; 3]>,
    /// Recorded sites in Source coordinates. Empty uses a generated footprint.
    pub flames_source: Vec<crate::RenderFireCell>,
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
            impact_velocity: None,
            flames_source: Vec::new(),
            radius: 140.0,
            age_sec,
            duration_sec: 7.0,
            alpha: 1.0,
        }
    }
}

/// Sheet index in the ground fire bind group array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireSheetId {
    MainFire = 0,
    MolotovOutline = 1,
    IncendiaryOutline = 2,
    MolotovCenter = 3,
    IncendiaryGas = 4,
    CtIgnitionBurst = 5,
    IncendiarySparks = 6,
    IncendiarySurface = 7,
    ImpactFlecks = 8,
}

/// Exact CS2 fire shader mode code matching `shaders/fire.wgsl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireShaderKind {
    MolotovMain = 0,
    MolotovCenter = 1,
    MolotovWarm = 2,
    MolotovGas = 3,
    MolotovOutline = 4,
    IncendiaryOutline = 5,
    IncendiaryCenter = 6,
    IncendiaryFlame = 7,
    IncendiaryGas = 8,
    CtIgnitionBurst = 9,
    CtIgnitionSpray = 10,
    /// Premultiplied dark soot smoke (`molotovEndSmoke` profile, see `emit_soot.rs`).
    Soot = 11,
    IncendiarySparks = 12,
    IncendiarySurface = 13,
    CtIgnitionSparks = 14,
    IncendiaryFlameSparks = 15,
    ImpactDebris = 16,
}

impl FireShaderKind {
    #[must_use]
    pub const fn is_outline_alpha_pass(self) -> bool {
        matches!(
            self,
            Self::MolotovOutline
                | Self::IncendiaryOutline
                | Self::IncendiaryFlame
                | Self::IncendiaryFlameSparks
                | Self::IncendiaryGas
                | Self::Soot
                | Self::ImpactDebris
        )
    }

    #[must_use]
    pub const fn depth_fade_width(self) -> f32 {
        match self {
            Self::MolotovOutline | Self::IncendiaryOutline => 3.0,
            Self::MolotovMain
            | Self::MolotovCenter
            | Self::IncendiaryCenter
            | Self::IncendiarySparks
            | Self::IncendiarySurface => 10.0,
            Self::CtIgnitionSparks => 1.0,
            Self::ImpactDebris => 0.0,
            Self::MolotovGas | Self::IncendiaryGas | Self::Soot => 20.0,
            Self::CtIgnitionBurst => 35.0,
            Self::MolotovWarm
            | Self::IncendiaryFlame
            | Self::IncendiaryFlameSparks
            | Self::CtIgnitionSpray => 30.0,
        }
    }

    #[must_use]
    pub const fn cover(self) -> f32 {
        match self {
            Self::MolotovOutline => 0.45,
            // RenderTrails uses 25% additive light in its color pass.
            Self::IncendiaryOutline => 0.75,
            Self::IncendiaryFlame | Self::IncendiaryFlameSparks => 0.5,
            Self::IncendiaryGas | Self::ImpactDebris | Self::Soot => 1.0,
            _ => 0.0,
        }
    }
}

/// Quad orientation mode for a CS2 fire particle.
#[derive(Debug, Clone, Copy)]
pub enum FireOrientation {
    /// Camera-facing billboard card rotated by `roll_rad` with `cropped`/`uncropped` framing.
    Billboard,
    /// Incendiary surface fuel follows the collision normal at a flame site.
    Surface { normal: Vec3 },
    /// Outward-tilted rising perimeter flame ribbon (CS2 `RenderTrails`).
    Trail {
        heading_rad: f32,
        lift: f32,
        incendiary: bool,
    },
    /// Vertical climbing flame hugging an obstacle wall normal.
    WallClimb { normal: Vec3 },
}

/// One generated fire particle ready for GPU upload or inspection in tests.
#[derive(Debug, Clone)]
pub struct FireParticle {
    pub pos_world: Vec3,
    pub width: f32,
    pub height: f32,
    pub roll_rad: f32,
    pub color: [f32; 4],
    pub sheet: FireSheetId,
    pub shader_kind: FireShaderKind,
    pub frame: FireFrame,
    pub orientation: FireOrientation,
    /// Optional shader extra (e.g. `gas_alpha_reference` for `IncendiaryGas`).
    pub extra: f32,
    /// Angular distance fade radius (0 disables angular fade).
    pub angular_radius: f32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FireSite {
    pub(super) pos: Vec3,
    pub(super) birth: f32,
    pub(super) strength: f32,
}

/// Active projected ground-fire field state collected per frame.
#[derive(Debug, Clone)]
pub(super) struct ActiveFireField {
    pub(super) sites: Vec<[f32; 4]>,
    pub(super) fire_age: f32,
    pub(super) strength: f32,
    pub(super) is_incendiary: bool,
    pub(super) box_min: Vec3,
    pub(super) box_max: Vec3,
}

/// Filtered CS2 animation sequence pools matching `968dc392:groundFireSprites.ts`.
pub(super) struct FireSequencePool {
    pub(super) main: Vec<FireSequence>,
    pub(super) molotov_warm: Vec<FireSequence>,
    pub(super) molotov_center: Vec<FireSequence>,
    pub(super) molotov_outline: Vec<FireSequence>,
    pub(super) incendiary_outline: Vec<FireSequence>,
    pub(super) incendiary_center: Vec<FireSequence>,
    pub(super) incendiary_fire: Vec<FireSequence>,
    pub(super) incendiary_gas: Vec<FireSequence>,
    pub(super) ct_ignition_burst: Vec<FireSequence>,
    pub(super) incendiary_sparks: Vec<FireSequence>,
    pub(super) incendiary_surface: Vec<FireSequence>,
    pub(super) impact_flecks: Vec<FireSequence>,
}
