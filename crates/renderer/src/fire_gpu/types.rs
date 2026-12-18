use glam::Vec3;
use vibe_cs_source_assets::{NativeSpriteFrame, NativeSpriteSequence};

use crate::smoke_gpu::MAX_SMOKE_CLOUDS;

pub(super) const MAX_FIRE_QUADS: usize = 4096;
pub(super) const MAX_ACTIVE_FIRE_FIELDS: usize = 8;
pub(super) const INFERNO_MAX_SITES: usize = 64;
pub(super) const MAX_BLOOM_SMOKE_SLOTS: usize = MAX_SMOKE_CLOUDS;
pub(super) const FALLBACK_FLAME_COUNT: usize = 11;
pub(super) const OUTLINE_SECTORS: usize = 6;
pub(super) const OUTLINE_RADIUS: f32 = 30.0;
pub(super) const CLIMB_PROBE_RAYS: usize = 24;
pub(super) const CLIMB_REACH: f32 = 36.0;
pub(super) const FIRE_MOTION_STEP: f32 = 1.0 / 64.0;
pub(super) const DAMPING_REF_HZ: f32 = 30.0;
pub(super) const GOLDEN_STEP: f32 = 0.618_034;

pub(super) const FIRE_SHEET_COUNT: usize = 6;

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
}

impl FireShaderKind {
    #[must_use]
    pub const fn is_outline_alpha_pass(self) -> bool {
        matches!(
            self,
            Self::MolotovOutline | Self::IncendiaryOutline | Self::Soot
        )
    }

    #[must_use]
    pub const fn depth_fade_width(self) -> f32 {
        match self {
            Self::MolotovOutline | Self::IncendiaryOutline => 3.0,
            Self::MolotovMain | Self::MolotovCenter | Self::IncendiaryCenter => 10.0,
            Self::CtIgnitionSpray => 15.0,
            Self::MolotovGas | Self::IncendiaryGas | Self::Soot => 20.0,
            Self::CtIgnitionBurst => 22.0,
            Self::MolotovWarm | Self::IncendiaryFlame => 30.0,
        }
    }

    #[must_use]
    pub const fn cover(self) -> f32 {
        match self {
            Self::MolotovOutline | Self::IncendiaryOutline => 0.45,
            // Soot is plain premultiplied-over smoke: it occludes flames and background.
            Self::Soot => 1.0,
            _ => 0.0,
        }
    }
}

/// Quad orientation mode for a CS2 fire particle.
#[derive(Debug, Clone, Copy)]
pub enum FireOrientation {
    /// Camera-facing billboard card rotated by `roll_rad` with `cropped`/`uncropped` framing.
    Billboard,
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
    pub frame: NativeSpriteFrame,
    pub orientation: FireOrientation,
    /// Optional shader extra (e.g. `gas_alpha_reference` for `IncendiaryGas`).
    pub extra: f32,
    /// Angular distance fade radius (0 disables angular fade).
    pub angular_radius: f32,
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
    pub(super) main: Vec<NativeSpriteSequence>,
    pub(super) molotov_warm: Vec<NativeSpriteSequence>,
    pub(super) molotov_center: Vec<NativeSpriteSequence>,
    pub(super) molotov_outline: Vec<NativeSpriteSequence>,
    pub(super) incendiary_outline: Vec<NativeSpriteSequence>,
    pub(super) incendiary_center: Vec<NativeSpriteSequence>,
    pub(super) incendiary_fire: Vec<NativeSpriteSequence>,
    pub(super) incendiary_gas: Vec<NativeSpriteSequence>,
    pub(super) ct_ignition_burst: Vec<NativeSpriteSequence>,
}
