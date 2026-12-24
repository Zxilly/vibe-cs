//! Parsed CS2 `.vpcf_c` KV3 particle graph profiles for utility and combat effects.

use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};

use super::NativeCasings;
use crate::{
    Encoding, Kv3Value, NativeMip, NativeTexture, Resource, Result, SourceAssetError, VpkArchive,
    decode_kv3,
};

#[cfg(test)]
mod tests;

/// Canonical CS2 utility and combat `.vpcf_c` particle graphs extracted into [`ParticleProfiles`].
pub(crate) const PARTICLE_GRAPHS: &[(&str, &str)] = &[
    ("flash", "particles/explosions_fx/explosion_flashbang"),
    ("heFlare", "particles/explosions_fx/explosion_hegrenade"),
    (
        "heBriefFlare",
        "particles/explosions_fx/explosion_hegrenade_brief",
    ),
    (
        "heLens",
        "particles/explosions_fx/explosion_hegrenade_flash_ana",
    ),
    (
        "heCore",
        "particles/explosions_fx/explosion_hegrenade_smoke_core",
    ),
    (
        "heGround",
        "particles/explosions_fx/explosion_hegrenade_smoke_ground",
    ),
    (
        "fireball",
        "particles/inferno_fx/molotov_explosion_child_fireball2",
    ),
    (
        "incendiaryFlame",
        "particles/inferno_fx/incendiary_child_flame01a",
    ),
    (
        "incendiaryGas",
        "particles/inferno_fx/incendiary_child_flame03a",
    ),
    ("molotovWarm", "particles/inferno_fx/molotov_child_flame01a"),
    ("molotovGas", "particles/inferno_fx/molotov_child_flame03a"),
    (
        "muzzleRifle",
        "particles/unified_weapon_fx/uweapon_muzflsh_ak47_primaryflash",
    ),
    (
        "muzzleAlternate",
        "particles/unified_weapon_fx/uweapon_muzflsh_ak47_primaryflash_alt",
    ),
    (
        "muzzleSniper",
        "particles/unified_weapon_fx/uweapon_muzflsh_awp_primaryflash",
    ),
    (
        "muzzlePistol",
        "particles/unified_weapon_fx/uweapon_muzzleflash_pist_fire",
    ),
    (
        "muzzlePistolAlternate",
        "particles/unified_weapon_fx/uweapon_muzzleflash_pist_fire_alt",
    ),
    (
        "muzzlePistolBeam",
        "particles/unified_weapon_fx/uweapon_muzzleflash_pist_beam",
    ),
    (
        "muzzlePistolLight",
        "particles/unified_weapon_fx/uweapon_muzzleflash_pist_fakelight",
    ),
    (
        "muzzleDeaglePov",
        "particles/unified_weapon_fx/uweapon_muzflsh_deagle_primaryflash_fps",
    ),
    (
        "muzzleDeagleLight",
        "particles/unified_weapon_fx/uweapon_muzflsh_deagle_fakelight",
    ),
    (
        "muzzleDeagleBeam",
        "particles/unified_weapon_fx/uweapon_muzflsh_gen_beam",
    ),
    (
        "muzzleDeagleSmokePov",
        "particles/unified_weapon_fx/uweapon_muzflsh_deagle_gen_smoke",
    ),
    (
        "muzzleSmg",
        "particles/unified_weapon_fx/uweapon_muzzleflash_subm_fire",
    ),
    (
        "muzzleSmgAlternate",
        "particles/unified_weapon_fx/uweapon_muzzleflash_subm_fire_alt",
    ),
    (
        "muzzleSmgLight",
        "particles/unified_weapon_fx/uweapon_muzzleflash_subm_fakelight",
    ),
    (
        "muzzleSmgSmoke",
        "particles/unified_weapon_fx/uweapon_muzzleflash_subm_smoke",
    ),
    (
        "muzzleSmgBeam",
        "particles/unified_weapon_fx/uweapon_muzzleflash_subm_beam",
    ),
    (
        "muzzleAugBeam",
        "particles/unified_weapon_fx/uweapon_muzflsh_aug_primarybeam",
    ),
    (
        "muzzleLight",
        "particles/unified_weapon_fx/uweapon_muzflsh_fakelight",
    ),
    (
        "muzzleSmoke",
        "particles/unified_weapon_fx/uweapon_muzflsh_gen_smoke",
    ),
    (
        "muzzleCore",
        "particles/unified_weapon_fx/uweapon_muzflsh_ak47_compensator_flash",
    ),
    (
        "muzzleSpark",
        "particles/unified_weapon_fx/uweapon_muzflsh_gen_spark",
    ),
    (
        "muzzleSmgSpark",
        "particles/unified_weapon_fx/uweapon_muzzleflash_subm_spark",
    ),
    (
        "muzzlePistolSpark",
        "particles/unified_weapon_fx/uweapon_muzzleflash_pist_spark",
    ),
    (
        "muzzleShotgunSpark",
        "particles/unified_weapon_fx/uweapon_muzflsh_shot_spark",
    ),
    (
        "muzzleMachineGunSpark",
        "particles/unified_weapon_fx/uweapon_muzflsh_mach_spark",
    ),
    (
        "muzzleSniperSpark",
        "particles/unified_weapon_fx/weapon_muzzleflash_awp_spark",
    ),
    (
        "casingDeagle",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_deagle",
    ),
    (
        "casing9mm",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_9mm",
    ),
    (
        "casing57",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_57",
    ),
    (
        "casing45",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_45acp",
    ),
    (
        "casingRifle",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_rifle",
    ),
    (
        "casingAwp",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_awp",
    ),
    (
        "casingShotgun",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_shotgun",
    ),
    (
        "casingMag7",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_shotgun_mag7",
    ),
    (
        "casingNova",
        "particles/weapons/cs_weapon_fx/weapon_shell_casing_shotgun_nova",
    ),
    (
        "tracerRifle",
        "particles/weapons/cs_weapon_fx/weapon_tracers_assrifle",
    ),
    (
        "tracerSmg",
        "particles/weapons/cs_weapon_fx/weapon_tracers_smg",
    ),
    (
        "tracerAug",
        "particles/weapons/cs_weapon_fx/weapon_tracers_assrifle_aug",
    ),
    (
        "tracerMachineGun",
        "particles/weapons/cs_weapon_fx/weapon_tracers_mach",
    ),
    (
        "tracerPistol",
        "particles/weapons/cs_weapon_fx/weapon_tracers_pistol",
    ),
    (
        "tracerSniper",
        "particles/weapons/cs_weapon_fx/weapon_tracers_rifle",
    ),
    (
        "tracerSsg",
        "particles/weapons/cs_weapon_fx/weapon_tracers_rifle_ssg",
    ),
    (
        "tracerScar",
        "particles/weapons/cs_weapon_fx/weapon_tracers_rifle_scar",
    ),
    (
        "tracerShotgun",
        "particles/weapons/cs_weapon_fx/weapon_tracers_shot",
    ),
    (
        "impactConcrete",
        "particles/impact_fx/impact_concrete_child_smoke",
    ),
    (
        "molotovFpFire",
        "particles/weapons/cs_weapon_fx/weapon_molotov_fp_fire",
    ),
    (
        "molotovFpGlow",
        "particles/weapons/cs_weapon_fx/weapon_molotov_fp_glow",
    ),
    (
        "molotovThrown",
        "particles/weapons/cs_weapon_fx/weapon_molotov_thrown_child1",
    ),
    (
        "molotovThrownGlow",
        "particles/weapons/cs_weapon_fx/weapon_molotov_thrown_glow",
    ),
    (
        "molotovExplodeFlash",
        "particles/inferno_fx/molotov_explosion_child_flash",
    ),
    (
        "molotovBrokenGlass",
        "particles/impact_fx/molotov_broken_glass",
    ),
    (
        "incendiarySparks",
        "particles/inferno_fx/incendiary_groundfire_fillsparks",
    ),
    (
        "smokeInit",
        "particles/explosions_fx/explosion_smokegrenade_init",
    ),
    (
        "heLight",
        "particles/explosions_fx/explosion_hegrenade_light",
    ),
    ("c4Light", "particles/explosions_fx/explosion_c4_light"),
    (
        "molotovLight",
        "particles/inferno_fx/molotov_groundfire_lighting",
    ),
    (
        "incendiaryLight",
        "particles/inferno_fx/incendiary_groundfire_lighting",
    ),
    // Wave 4B: `explosion_hegrenade_brief` / groundfire / impact / blood child systems.
    (
        "heBriefDebris",
        "particles/explosions_fx/explosion_hegrenade_brief_debris",
    ),
    (
        "heBriefEmbers",
        "particles/explosions_fx/explosion_hegrenade_brief_embers",
    ),
    (
        "heBriefSmokeBlasts",
        "particles/explosions_fx/explosion_hegrenade_brief_smoke_blasts",
    ),
    (
        "heBriefSmokeGround",
        "particles/explosions_fx/explosion_hegrenade_brief_smoke_ground",
    ),
    (
        "molotovEmbers",
        "particles/inferno_fx/molotov_groundfire_child_embers",
    ),
    (
        "molotovBase",
        "particles/inferno_fx/molotov_groundfire_child_base",
    ),
    (
        "molotovEndSmoke",
        "particles/inferno_fx/molotov_groundfire_endcap_groundsmoke",
    ),
    (
        "incendiaryNapalm",
        "particles/inferno_fx/incendiary_groundfire_filler_napalm",
    ),
    (
        "impactGlassBits",
        "particles/impact_fx/impact_glass_child_bits",
    ),
    (
        "impactConcreteBase",
        "particles/impact_fx/impact_concrete_child_base",
    ),
    ("helmetSparks", "particles/impact_fx/impact_helmet_headshot"),
    (
        "helmetContact",
        "particles/impact_fx/impact_helmet_headshot_spark",
    ),
    (
        "helmetTrails",
        "particles/impact_fx/impact_metal_sparks_trailing",
    ),
    (
        "helmetGlow",
        "particles/impact_fx/impact_helmet_headshot_glow",
    ),
    ("helmetHalo", "particles/impact_fx/impact_metal_child_glow2"),
    (
        "screenHitFront",
        "particles/blood_impact/blood_impact_localfrontenemy_splatter_lft",
    ),
    (
        "screenHitRear",
        "particles/blood_impact/blood_impact_localrearhit_splatter",
    ),
    (
        "screenHitDirectional",
        "particles/blood_impact/blood_impact_lp_spray",
    ),
    (
        "screenHitSimple",
        "particles/blood_impact/blood_impact_localfrontsimple",
    ),
    (
        "bloodTrailLow",
        "particles/blood_impact/blood_impact_low_vis_spray_trail",
    ),
    (
        "bloodTrailMed",
        "particles/blood_impact/blood_impact_med_vis_spray_trail",
    ),
    (
        "bloodTrailHigh",
        "particles/blood_impact/blood_impact_high_vis_spray_trail",
    ),
    (
        "bloodAwayMed",
        "particles/blood_impact/blood_impact_med_spray_away",
    ),
    (
        "bloodAwayHigh",
        "particles/blood_impact/blood_impact_high_spray_away",
    ),
    (
        "bloodForward",
        "particles/blood_impact/blood_impact_low_forw_spray",
    ),
    (
        "bloodMistLow",
        "particles/blood_impact/blood_impact_low_mist_away",
    ),
    (
        "bloodMist",
        "particles/blood_impact/blood_impact_med_mist_away",
    ),
    (
        "bloodMistHigh",
        "particles/blood_impact/blood_impact_high_mist_away",
    ),
    (
        "bloodSpray",
        "particles/blood_impact/blood_impact_med_vis_spray",
    ),
    (
        "bloodSprayHigh",
        "particles/blood_impact/blood_impact_high_vis_spray",
    ),
];

/// `[min, max]` scalar range extracted from a `.vpcf_c` operator.
pub type ParticleRange = [f32; 2];
/// 3-component vector or RGB color extracted from a `.vpcf_c` operator.
pub type ParticleVector = [f32; 3];
/// Hermite spline knots `[x, y, slope_in, slope_out]` sorted by strictly increasing `x`.
pub type ParticleCurve = Vec<[f32; 4]>;

/// The signed `m_flBiasParameter` from a `PF_TYPE_RANDOM_BIASED` input.
/// This differs from the unit-space `m_flBias` on an operator.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ParticleBias {
    Standard(f32),
    Exponential(f32),
}

/// Collection of authored CS2 `.vpcf_c` particle profiles keyed by effect id.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleProfiles(pub BTreeMap<String, ParticleProfile>);

pub(super) struct ParticleGradients {
    pub tracer: [NativeTexture; 2],
    pub blood: NativeTexture,
}

/// The lookup rows used by world blood sprites and ribbons, in shader order.
/// The heavy spray uses the same ramp as the medium spray's second renderer.
const BLOOD_ROWS: [(&str, usize); 5] = [
    ("bloodSpray", 0),
    ("bloodSpray", 1),
    ("bloodTrailLow", 0),
    ("bloodTrailMed", 0),
    ("bloodTrailHigh", 0),
];

/// Distance-based alpha attenuation parameters extracted from `heLens`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistanceAlpha {
    pub input: ParticleRange,
    pub output: ParticleRange,
    pub curve: ParticleCurve,
}

/// Two-colour `C_OP_RenderTrails` ribbons emitted from a muzzle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleTrail {
    pub count: u32,
    pub head_color: ParticleVector,
    pub tail_color: ParticleVector,
    pub radius_taper: f32,
    pub min_length: f32,
    pub time_ramp: f32,
    pub pov_time_scale: f32,
    #[serde(default)]
    pub shared_time: bool,
    pub ring: Option<TrailRing>,
    pub bloom_layers: Arc<[TrailBloomLayer]>,
}

/// An evenly spaced `C_INIT_RingWave` in the muzzle attachment's local space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrailRing {
    pub particles_per_orbit: f32,
    pub initial_radius: f32,
    pub pitch_degrees: f32,
}

/// A bloom-only `RenderTrails` shares its particle with the visible trail.
/// The middle pistol layer samples `flame_omni` on the same frame clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrailBloomLayer {
    pub flame: bool,
    pub head_color: ParticleVector,
    pub tail_color: ParticleVector,
    pub tint: ParticleVector,
    pub overbright: f32,
    pub radius_scale: f32,
    pub taper: f32,
    pub lighten: bool,
}

/// The general spark graph draws two additive trails on the same particle.
/// SMGs and pistols reserve their second renderer for the bloom pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SparkLayer {
    pub length_scale: f32,
    pub fade_in: f32,
    pub radius_scale: f32,
    pub taper: f32,
    pub max_size: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleSpark {
    pub burst: ParticleRange,
    pub spawn_radius: f32,
    pub trail_end: Option<f32>,
    pub trail_curve: Option<ParticleCurve>,
    pub layers: Vec<SparkLayer>,
}

/// A `RenderTrails` pass on a moving bullet. The base sparkle and sheet
/// overlay have separate length ramps, bounds and texture transforms.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TracerLayer {
    pub radius_scale: f32,
    pub length_fade_in: f32,
    pub size: ParticleRange,
    pub fade_size: Option<ParticleRange>,
    pub texture_scale: [f32; 2],
    pub texture_offset: [f32; 2],
}

/// One particle moves from the muzzle to CP1. CP3.x selects the two
/// endpoint multipliers in each of the trail time and radius remaps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleTracer {
    pub fade_in: ParticleRange,
    pub fade_out_start: f32,
    pub time_scale: ParticleRange,
    pub radius_scale: ParticleRange,
    pub distance: ParticleRange,
    pub distance_scale: ParticleRange,
    pub lifetime_distance: Option<ParticleRange>,
    pub layers: [TracerLayer; 2],
}

/// A line of fixed particles whose texture scrolls from CP0 to CP1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleRope {
    pub nodes: u32,
    pub subdivisions: u32,
    pub world_size: f32,
    pub scroll_rate: f32,
    pub offset: f32,
    pub texture_scale: [f32; 2],
    pub texture_offset: [f32; 2],
    pub noise_scale: [f32; 2],
    pub noise_offset: [f32; 2],
    pub noise_u: ParticleRange,
    pub noise_v: ParticleCurve,
    pub distortion: ParticleCurve,
    pub distortion_bounds: ParticleRange,
    /// CP2 and CP5 each remap the length of this path into a life multiplier.
    pub life_distance: f32,
    pub max_life: f32,
    pub scale_distance: f32,
    pub min_scale: f32,
    pub node_alpha: ParticleRange,
    pub bloom_tint: ParticleVector,
}

/// Local blood initializers scale the screen position about CP6 (screen centre).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenHitWarp {
    pub min: ParticleVector,
    pub max: ParticleVector,
    pub damage_curve: ParticleCurve,
}

/// Secondary multiplicative RGBA layer and its authored blend weight.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MuzzleLayer {
    /// Static ring shared by the visible flash and its bloom.
    Ring(f32),
    /// Animated steam multiplied into the isolated bloom renderer only.
    BloomSteam(f32),
}

/// ANIMMOTIONVEC defaults to the motion VTEX's signed `MotionVecMax`.
/// Some renderers override it independently for each axis, in color texels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MotionScale {
    Texture,
    Texels([f32; 2]),
}

fn motion_scale(renderer: &Kv3Value) -> Option<MotionScale> {
    array(renderer, "m_vecTexturesInput").iter().find(|layer| {
        layer.get("m_nTextureType").and_then(|v| v.string().ok())
            == Some("SPRITECARD_TEXTURE_ANIMMOTIONVEC")
            && layer.get("m_bEnabled").and_then(|v| v.boolean().ok()) != Some(false)
    })?;
    Some(
        pair(renderer, "m_flMotionVectorScaleU", "m_flMotionVectorScaleV")
            .map_or(MotionScale::Texture, MotionScale::Texels),
    )
}

fn muzzle_layer(renderer: &Kv3Value, texture: &str) -> Option<f32> {
    let layer = array(renderer, "m_vecTexturesInput")
        .iter()
        .skip(1)
        .find(|layer| {
            layer.get("m_hTexture").and_then(|v| v.string().ok()) == Some(texture)
                && layer.get("m_bEnabled").and_then(|v| v.boolean().ok()) != Some(false)
                && layer.get("m_nTextureChannels").is_none()
        })?;
    Some(number(layer, "m_flTextureBlend").unwrap_or(1.))
}

/// Authored particle parameters sampled by the renderer's utility and combat effect layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleProfile {
    pub life: Option<ParticleRange>,
    pub life_bias: Option<ParticleBias>,
    /// Normalized starting age from `C_INIT_AgeNoise`.
    pub age_noise: Option<ParticleRange>,
    pub radius: Option<ParticleRange>,
    pub radius_bias: Option<ParticleBias>,
    pub alpha: Option<ParticleRange>,
    /// Secondary alpha (field 16) initialized from particle number.
    pub alpha2_curve: Option<ParticleCurve>,
    /// Secondary alpha initialized from CP3.x when the shot belongs to the viewmodel.
    pub pov_alpha2_scale: Option<f32>,
    pub alpha_scale: Option<f32>,
    pub roll_degrees: Option<ParticleRange>,
    /// Model yaw at emission, from `C_INIT_InitFloat` attribute 12.
    pub casing_yaw_degrees: Option<ParticleRange>,
    /// Spin about the vertical axis from `C_OP_RotateVector`, in degrees/s.
    pub rotation_rate: Option<ParticleRange>,
    /// The `C_OP_RenderModels` entry in `NativeCasings::models`, before particle scaling.
    pub casing_model: Option<usize>,
    pub color: Option<[ParticleVector; 2]>,
    pub color_fade: Option<ParticleVector>,
    pub color_fade_window: Option<ParticleRange>,
    pub radius_curve: Option<ParticleCurve>,
    /// Control point scaling and normalized-age opacity for screen-space hits.
    pub damage_radius: Option<ParticleCurve>,
    pub damage_lifetime: Option<ParticleCurve>,
    pub screen_warp: Option<ScreenHitWarp>,
    pub opacity_curve: Option<ParticleCurve>,
    /// Local damage glow runs on collection seconds, separately from field 39.
    pub screen_glow_alpha: Option<ParticleCurve>,
    pub screen_glow_fade: Option<ParticleCurve>,
    pub screen_glow_radius: Option<f32>,
    /// Per-burst multiplier of the particle's normalized index (attribute 18).
    pub collection_scale: Option<ParticleRange>,
    /// Remaps the particle number into the burst coordinate before scaling.
    pub collection_curve: Option<ParticleCurve>,
    pub frame_curve: Option<ParticleCurve>,
    /// Bias of the normalized lifetime mapped to manual sprite frame 38.
    pub frame_bias: Option<f32>,
    /// Field 38 either remaps a burst coordinate or draws a frame directly.
    pub frame_remap: Option<ParticleRange>,
    pub frame_random: Option<ParticleRange>,
    /// Varying uniform initializers share one frame draw per four-particle batch.
    pub frame_random_varying: Option<bool>,
    pub frame_ramp: Option<f32>,
    pub life_curve: Option<ParticleRange>,
    pub radius_scale: Option<f32>,
    /// Initializer scale applied to radius when the FPS graph sets CP3.x to one.
    pub pov_radius_scale: Option<f32>,
    /// `[start_scale, end_scale, bias]` from `C_OP_InterpolateRadius`.
    pub growth: Option<[f32; 3]>,
    pub gravity: Option<ParticleVector>,
    pub drag: Option<f32>,
    pub velocity: Option<[ParticleVector; 2]>,
    pub max_velocity: Option<f32>,
    pub offset: Option<[ParticleVector; 2]>,
    pub local_offset: Option<[ParticleVector; 2]>,
    /// Earliest time at which the position can follow the emitter again.
    pub position_lock_start: Option<f32>,
    /// First simulation interval for effects which request one minimum frame.
    pub min_sim_time: Option<f32>,
    pub max_sim_time: Option<f32>,
    pub fade_out: Option<ParticleRange>,
    pub fade_out_absolute: bool,
    pub birth_times: Vec<f32>,
    pub speed: Option<ParticleRange>,
    pub trail_time: Option<ParticleRange>,
    pub trail_time_bias: Option<ParticleBias>,
    pub trail: Option<ParticleTrail>,
    pub spark: Option<ParticleSpark>,
    pub tracer: Option<Box<ParticleTracer>>,
    pub rope: Option<Box<ParticleRope>>,
    pub max_trail_length: Option<f32>,
    pub overbright: Option<f32>,
    pub add_self: Option<f32>,
    pub muzzle_layer: Option<MuzzleLayer>,
    pub motion_scale: Option<MotionScale>,
    pub bloom_overbright: Option<f32>,
    pub bloom_alpha_scale: Option<f32>,
    /// First isolated renderer's blend mode. None when there is no bloom renderer.
    pub bloom_lighten: Option<bool>,
    pub render_tint: Option<ParticleVector>,
    /// Projected sprite diameter as a fraction of the viewport height.
    pub fade_size: Option<ParticleRange>,
    pub distance_alpha: Option<DistanceAlpha>,
    /// Particle light radius scale (`C_OP_RenderDeferredLight` / `C_OP_RenderOmni2Light`).
    pub light_radius_scale: Option<f32>,
    /// Particle light color (`m_vecColorScale` or `m_ColorScale`, 0..255 or 0..1).
    pub light_color: Option<ParticleVector>,
    /// Particle light brightness (`m_flBrightness` / `m_flAlphaScale`).
    pub light_intensity: Option<f32>,
    /// Particles created at system startup, independent of the particle budget.
    pub initial_particles: Option<u32>,
    /// Instantaneous emitter count at the high particle detail setting (LOD 2).
    pub high_detail_burst: Option<u32>,
    /// Particle budget / burst size (`m_nMaxParticles`).
    #[serde(default)]
    pub max_particles: Option<u32>,
}

fn read_particle_graph(package: &VpkArchive, resource: &str) -> Result<Kv3Value> {
    let bytes = package.read(&format!("{resource}.vpcf_c"))?;
    decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data).map_err(|error| {
        SourceAssetError::InvalidResource {
            offset: 0,
            message: format!("{resource}: {error}"),
        }
    })
}

/// The pistol parent supplies CP3.x for fire card size and CP1.x for the
/// light radius. An absent world-origin offset on a driver means zero.
fn pistol_scales(parent: &Kv3Value, value: &Kv3Value) -> Option<[f32; 2]> {
    let cp = value.get("m_nControlPoint")?.integer().ok()?;
    let sample = |name: &str| {
        let config = array(parent, "m_controlPointConfigurations")
            .iter()
            .find(|c| c.get("m_name").and_then(|v| v.string().ok()) == Some(name))?;
        let driver = array(config, "m_drivers")
            .iter()
            .find(|d| d.get("m_iControlPoint").and_then(|v| v.integer().ok()) == Some(cp))?;
        let x = driver
            .get("m_vecOffset")
            .and_then(vector)
            .unwrap_or_default()[0];
        match value.get("m_nMapType")?.string().ok()? {
            "PF_MAP_TYPE_DIRECT" => Some(x),
            "PF_MAP_TYPE_MULT" => Some(x * number(value, "m_flMultFactor")?),
            "PF_MAP_TYPE_REMAP" => {
                let [lo, hi] = pair(value, "m_flInput0", "m_flInput1")?;
                let [start, end] = pair(value, "m_flOutput0", "m_flOutput1")?;
                let span = hi - lo;
                (span != 0.).then(|| start + (end - start) * ((x - lo) / span).clamp(0., 1.))
            }
            _ => None,
        }
    };
    let world = sample("thirdperson")?;
    let pov = sample("fps_view")?;
    (world > 0. && (pov / world).is_finite()).then_some([world, pov / world])
}

impl ParticleProfiles {
    /// Looks up an authored particle profile by canonical id (e.g. `"heFlare"`, `"muzzleRifle"`).
    pub fn get(&self, id: &str) -> Option<&ParticleProfile> {
        self.0.get(id)
    }

    /// Number of loaded particle profiles.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether no particle profiles are present.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Iterates over `(id, profile)` pairs in deterministic key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &ParticleProfile)> {
        self.0.iter().map(|(id, profile)| (id.as_str(), profile))
    }

    pub(super) fn read(package: &VpkArchive) -> Result<(Self, NativeCasings, ParticleGradients)> {
        let mut profiles = BTreeMap::new();
        let mut casings = NativeCasings::default();
        let mut gradients = None;
        let mut blood_rows = vec![Vec::new(); BLOOD_ROWS.len()];
        let pistol = read_particle_graph(
            package,
            "particles/unified_weapon_fx/uweapon_muzzleflash_pist",
        )?;
        for &(id, resource) in PARTICLE_GRAPHS {
            let graph = read_particle_graph(package, resource)?;
            let mut profile = ParticleProfile::from_kv3(id, &graph);
            for (row, (name, index)) in blood_rows.iter_mut().zip(BLOOD_ROWS) {
                if name == id {
                    *row = array(&graph, "m_Renderers")
                        .get(index)
                        .and_then(|op| {
                            array(op, "m_vecTexturesInput")
                                .iter()
                                .find_map(|layer| layer.get("m_Gradient"))
                        })
                        .and_then(gradient_bytes)
                        .ok_or_else(|| SourceAssetError::InvalidResource {
                            offset: 0,
                            message: format!(
                                "missing blood gradient in {resource} renderer {index}"
                            ),
                        })?;
                }
            }
            if profile.tracer.is_some() {
                // All weapon trails share a sheet pair and its two lookup
                // textures. The rope graphs bind distortion maps instead.
                let ramps =
                    tracer_gradients(&graph).ok_or_else(|| SourceAssetError::InvalidResource {
                        offset: 0,
                        message: format!("missing tracer gradients in {resource}"),
                    })?;
                if gradients.get_or_insert_with(|| ramps.clone()) != &ramps {
                    return Err(SourceAssetError::InvalidResource {
                        offset: 0,
                        message: format!("unexpected tracer gradients in {resource}"),
                    });
                }
            }
            let scale = match id {
                "muzzlePistol" | "muzzlePistolAlternate" => {
                    operator(array(&graph, "m_Renderers"), "C_OP_RenderSprites")
                        .and_then(|op| op.get("m_flRadiusScale"))
                }
                "muzzlePistolLight" => array(&graph, "m_Initializers")
                    .iter()
                    .filter(|op| class(op) == "C_INIT_InitFloat")
                    .filter_map(|op| op.get("m_InputValue"))
                    .find(|v| number(v, "m_nControlPoint") == Some(1.)),
                _ => None,
            };
            if let Some([world, pov_multiplier]) = scale.and_then(|v| pistol_scales(&pistol, v)) {
                profile.radius_scale = Some(world);
                profile.pov_radius_scale = Some(pov_multiplier);
            }
            if id.starts_with("casing") {
                let model = operator(array(&graph, "m_Renderers"), "C_OP_RenderModels")
                    .and_then(|renderer| array(renderer, "m_ModelList").first())
                    .and_then(|entry| entry.get("m_model"))
                    .and_then(|path| path.string().ok())
                    .ok_or_else(|| SourceAssetError::InvalidResource {
                        offset: 0,
                        message: format!("missing casing model in {resource}"),
                    })?;
                profile.casing_model = Some(casings.load(package, model)?);
            }
            profiles.insert(id.to_owned(), profile);
        }
        let profiles = Self(profiles);
        profiles.check()?;
        let gradients = gradients.ok_or_else(|| SourceAssetError::InvalidResource {
            offset: 0,
            message: "no RenderTrails tracer gradients".into(),
        })?;
        Ok((
            profiles,
            casings,
            ParticleGradients {
                tracer: gradients,
                blood: gradient_atlas(blood_rows),
            },
        ))
    }

    pub(crate) fn check(&self) -> Result<()> {
        if !self.is_empty()
            && (self.0.len() != PARTICLE_GRAPHS.len()
                || PARTICLE_GRAPHS
                    .iter()
                    .any(|(id, _)| !self.0.contains_key(*id)))
        {
            return Err(SourceAssetError::InvalidResource {
                offset: 0,
                message: "unexpected authored particle profiles".to_owned(),
            });
        }
        Ok(())
    }
}

impl ParticleProfile {
    pub(crate) fn from_kv3(id: &str, graph: &Kv3Value) -> Self {
        let initializers = array(graph, "m_Initializers");
        let operators = array(graph, "m_Operators");
        let emitters = array(graph, "m_Emitters");
        let renderers = array(graph, "m_Renderers");
        let renderer = renderers.iter().find(|op| {
            matches!(
                class(op),
                "C_OP_RenderSprites"
                    | "C_OP_RenderTrails"
                    | "C_OP_RenderModels"
                    | "C_OP_RenderRopes"
            ) && !flag(op, "m_bOnlyRenderInEffectsBloomPass")
        });
        let bloom = renderers.iter().find(|op| {
            flag(op, "m_bOnlyRenderInEffectsBloomPass") && !flag(op, "m_bDisableOperator")
        });
        let lighten = |op: &Kv3Value| {
            op.get("m_nOutputBlendMode").and_then(|v| v.string().ok())
                == Some("PARTICLE_OUTPUT_BLEND_MODE_LIGHTEN")
        };
        let light_renderer = renderers.iter().find(|op| {
            matches!(
                class(op),
                "C_OP_RenderDeferredLight" | "C_OP_RenderOmni2Light" | "C_OP_RenderStandardLight"
            ) && !flag(op, "m_bDisableOperator")
        });
        let field = |index| {
            initializers
                .iter()
                .filter(move |op| {
                    class(op) == "C_INIT_InitFloat"
                        && op
                            .get("m_nOutputField")
                            .and_then(|n| n.integer().ok())
                            .unwrap_or(3)
                            == index
                })
                .filter_map(|op| op.get("m_InputValue"))
        };
        let authored = |index| field(index).find(|value| float_range(value).is_some());
        let authored_range = |index| authored(index).and_then(float_range);
        let random_frame = field(38).find(|value| {
            value.get("m_nType").and_then(|v| v.string().ok()) == Some("PF_TYPE_RANDOM_UNIFORM")
        });
        let collection = |index| {
            initializers.iter().find_map(|op| {
                if class(op) != "C_INIT_InitFloatCollection"
                    || op.get("m_nOutputField")?.integer().ok()? != index
                {
                    return None;
                }
                op.get("m_InputValue")
                    .filter(|value| float_range(value).is_some())
            })
        };
        let collection_range = |index| collection(index).and_then(float_range);
        let ramp_rate = |index| {
            operators.iter().find_map(|op| {
                if class(op) != "C_OP_RampScalarLinearSimple"
                    || op.get("m_nField")?.integer().ok()? != index
                {
                    return None;
                }
                number(op, "m_Rate")
            })
        };
        let pov_scale = |index| {
            field(index).find_map(|value| {
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_CONTROL_POINT_COMPONENT"
                    && number(value, "m_nControlPoint") == Some(3.)
                    && value.get("m_nMapType")?.string().ok()? == "PF_MAP_TYPE_REMAP")
                    .then(|| number(value, "m_flOutput1"))
                    .flatten()
            })
        };
        let damage_scale = |index| {
            field(index).find_map(|value| {
                // CP0 in lp_spray adds radius from the incidence angle. Only
                // CP1 carries damage for the lifetime and radius multipliers.
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_CONTROL_POINT_COMPONENT"
                    && number(value, "m_nControlPoint") == Some(1.))
                .then(|| curve(value))
                .flatten()
            })
        };
        let screen_glow = renderers.iter().find(|op| {
            id.starts_with("screenHit")
                && op
                    .get("m_flAlphaScale")
                    .and_then(|scale| scale.get("m_nType"))
                    .and_then(|ty| ty.string().ok())
                    == Some("PF_TYPE_COLLECTION_AGE")
        });
        let animated_curve = |index| {
            operators
                .iter()
                .filter(|op| {
                    class(op) == "C_OP_SetFloat" && number(op, "m_nOutputField") == Some(index)
                })
                .find_map(|op| op.get("m_InputValue").and_then(curve))
        };
        let growth = operator(operators, "C_OP_InterpolateRadius").map(|op| {
            [
                number(op, "m_flStartScale").unwrap_or(1.0),
                number(op, "m_flEndScale").unwrap_or(1.0),
                number(op, "m_flBias").filter(|v| *v != 0.).unwrap_or(0.5),
            ]
        });
        let movement = operator(operators, "C_OP_BasicMovement");
        let deagle_smoke = id == "muzzleDeagleSmokePov";
        let smoke_sphere =
            operator(initializers, "C_INIT_CreateWithinSphereTransform").filter(|_| deagle_smoke);
        let fade_out = operator(operators, "C_OP_FadeOut");
        let random_color = operator(initializers, "C_INIT_RandomColor");
        let constant_color = graph.get("m_ConstantColor").and_then(vector);
        let colors = random_color.and_then(|op| {
            let min = op.get("m_ColorMin").and_then(vector).or(constant_color);
            let max = op
                .get("m_ColorMax")
                .and_then(vector)
                .or_else(|| op.get("m_TintMax").and_then(vector))
                .or(constant_color);
            Some([min.or(max)?, max.or(min)?])
        });
        let color_fade = operator(operators, "C_OP_ColorInterpolate");
        let velocity = |class_name| {
            operator(initializers, class_name).and_then(|op| {
                vectors(
                    op,
                    "m_LocalCoordinateSystemSpeedMin",
                    "m_LocalCoordinateSystemSpeedMax",
                )
            })
        };
        let sphere_velocity = velocity("C_INIT_CreateWithinSphereTransform");
        let spark = id.starts_with("muzzle") && id.ends_with("Spark");
        let random_velocity = velocity("C_INIT_VelocityRandom");
        let speed = operator(initializers, "C_INIT_MoveBetweenPoints")
            .and_then(|op| pair(op, "m_flSpeedMin", "m_flSpeedMax"));
        let ring = operator(initializers, "C_INIT_RingWave");
        let offset = operator(initializers, "C_INIT_RemapScalarToVector")
            .and_then(|op| vectors(op, "m_vecOutputMin", "m_vecOutputMax"));
        let birth_times = emitters
            .iter()
            .filter(|op| class(op) == "C_OP_InstantaneousEmitter")
            .map(|op| number(op, "m_flStartTime").unwrap_or(0.0))
            .collect();
        let count = |name| u32::try_from(graph.get(name)?.integer().ok()?).ok();
        Self {
            // The Deagle's final lifetime initializer replaces the random
            // range with CP3.x's output for the first-person effect.
            life: if deagle_smoke {
                pov_scale(1).map(|seconds| [seconds; 2])
            } else {
                authored_range(1)
            },
            life_bias: authored(1).filter(|_| !deagle_smoke).and_then(random_bias),
            age_noise: operator(initializers, "C_INIT_AgeNoise").and_then(|op| {
                Some([
                    number(op, "m_flAgeMin").unwrap_or(0.),
                    number(op, "m_flAgeMax")?,
                ])
            }),
            radius: authored_range(3)
                .or_else(|| {
                    operator(initializers, "C_INIT_CreationNoise")
                        .and_then(|op| pair(op, "m_flOutputMin", "m_flOutputMax"))
                })
                .or_else(|| number(graph, "m_flConstantRadius").map(|n| [n; 2])),
            radius_bias: authored(3).and_then(random_bias),
            alpha: authored_range(7),
            alpha2_curve: field(16).find_map(|value| {
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_PARTICLE_NUMBER")
                    .then(|| curve(value))
                    .flatten()
            }),
            pov_alpha2_scale: pov_scale(16),
            alpha_scale: renderer.and_then(|op| number(op, "m_flAlphaScale")),
            roll_degrees: authored_range(4),
            casing_yaw_degrees: renderer
                .filter(|op| class(op) == "C_OP_RenderModels")
                .and_then(|_| authored_range(12)),
            rotation_rate: operator(operators, "C_OP_RotateVector")
                .and_then(|op| pair(op, "m_flRotRateMin", "m_flRotRateMax")),
            casing_model: None,
            color: colors.or_else(|| constant_color.map(|rgb| [rgb; 2])),
            color_fade: color_fade.and_then(|op| op.get("m_ColorFade").and_then(vector)),
            color_fade_window: color_fade.map(|op| {
                [
                    number(op, "m_flFadeStartTime").unwrap_or(0.0),
                    number(op, "m_flFadeEndTime").unwrap_or(1.0),
                ]
            }),
            radius_curve: field(3).find_map(curve),
            damage_radius: damage_scale(3),
            damage_lifetime: damage_scale(1),
            screen_warp: operator(initializers, "C_INIT_PositionWarpScalar")
                .filter(|_| id.starts_with("screenHit"))
                .and_then(|op| {
                    Some(ScreenHitWarp {
                        min: op.get("m_vecWarpMin").and_then(vector).unwrap_or([1.; 3]),
                        max: op.get("m_vecWarpMax").and_then(vector).unwrap_or([1.; 3]),
                        damage_curve: curve(op.get("m_InputValue")?)?,
                    })
                }),
            opacity_curve: animated_curve(39.),
            screen_glow_alpha: screen_glow.and_then(|op| curve(op.get("m_flAlphaScale")?)),
            screen_glow_fade: screen_glow
                .and_then(|op| curve(op.get("m_vecColorScale")?.get("m_FloatInterp")?)),
            screen_glow_radius: screen_glow.and_then(|op| number(op, "m_flRadiusScale")),
            collection_scale: collection_range(18),
            collection_curve: field(18).find_map(|value| {
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_PARTICLE_NUMBER")
                    .then(|| curve(value))
                    .flatten()
            }),
            frame_remap: field(38).find_map(|value| {
                if value.get("m_nType")?.string().ok()? != "PF_TYPE_PARTICLE_FLOAT"
                    || value.get("m_nMapType")?.string().ok()? != "PF_MAP_TYPE_REMAP"
                {
                    return None;
                }
                pair(value, "m_flOutput0", "m_flOutput1")
            }),
            // Uniform frame inputs retain inactive remap fields in the VPCF.
            // The card and beam vertex streams contain the raw draw plus the ramp.
            frame_random: random_frame.and_then(float_range),
            frame_random_varying: random_frame.map(|value| {
                value.get("m_nRandomMode").and_then(|v| v.string().ok())
                    == Some("PF_RANDOM_MODE_VARYING")
            }),
            frame_ramp: ramp_rate(38),
            frame_curve: animated_curve(38.),
            frame_bias: operators.iter().find_map(|op| {
                if class(op) != "C_OP_SetFloat" || number(op, "m_nOutputField") != Some(38.) {
                    return None;
                }
                let value = op.get("m_InputValue")?;
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_PARTICLE_AGE_NORMALIZED"
                    && value.get("m_nMapType")?.string().ok()? == "PF_MAP_TYPE_REMAP_BIASED")
                    .then(|| number(value, "m_flBiasParameter"))
                    .flatten()
            }),
            life_curve: field(1).find_map(|value| {
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_COLLECTION_AGE")
                    .then(|| pair(value, "m_flOutput0", "m_flOutput1"))
                    .flatten()
            }),
            radius_scale: renderer.and_then(|op| {
                let scale = op.get("m_flRadiusScale")?;
                // The Deagle FPS graph drives CP3.x to 1 for the viewmodel.
                if id == "muzzleDeaglePov"
                    && number(scale, "m_nControlPoint") == Some(3.)
                    && scale.get("m_nMapType")?.string().ok()? == "PF_MAP_TYPE_REMAP"
                {
                    return number(scale, "m_flOutput1");
                }
                scalar(scale)
            }),
            pov_radius_scale: pov_scale(3),
            growth,
            gravity: movement.and_then(|op| op.get("m_Gravity").and_then(vector)),
            drag: movement.and_then(|op| number(op, "m_fDrag")),
            velocity: if let Some(sphere) = smoke_sphere {
                // This sphere collapses to the positive local X axis.
                let radial = pair(sphere, "m_fSpeedMin", "m_fSpeedMax");
                sphere_velocity.zip(radial).map(|(mut v, speed)| {
                    for i in 0..2 {
                        v[i][0] += speed[i];
                    }
                    v
                })
            } else if matches!(id, "muzzleSmoke" | "muzzleAugBeam" | "muzzleDeagleBeam") {
                sphere_velocity.zip(random_velocity).map(|(a, b)| {
                    std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] + b[i][j]))
                })
            } else {
                operator(initializers, "C_INIT_InitialVelocityNoise")
                    .filter(|_| spark)
                    .and_then(|op| vectors(op, "m_vecOutputMin", "m_vecOutputMax"))
                    .or(random_velocity)
                    .or(sphere_velocity)
            },
            max_velocity: operator(operators, "C_OP_MaxVelocity")
                .and_then(|op| number(op, "m_flMaxVelocity")),
            offset,
            local_offset: operator(initializers, "C_INIT_PositionOffset")
                .filter(|op| flag(op, "m_bLocalCoords"))
                .and_then(|op| vectors(op, "m_OffsetMin", "m_OffsetMax"))
                .or_else(|| {
                    pair(smoke_sphere?, "m_fRadiusMin", "m_fRadiusMax")
                        .map(|r| r.map(|x| [x, 0., 0.]))
                }),
            position_lock_start: operator(operators, "C_OP_PositionLock")
                .and_then(|op| number(op, "m_flStartTime_min")),
            min_sim_time: (count("m_nMinimumFrames") == Some(1))
                .then(|| number(graph, "m_flMinimumSimTime"))
                .flatten(),
            max_sim_time: number(graph, "m_flMaximumSimTime"),
            fade_out: fade_out
                .and_then(|op| pair(op, "m_flFadeOutTimeMin", "m_flFadeOutTimeMax"))
                .or_else(|| {
                    operator(operators, "C_OP_FadeOutSimple")
                        .and_then(|op| number(op, "m_flFadeOutTime"))
                        .map(|n| [n; 2])
                }),
            fade_out_absolute: fade_out
                .and_then(|op| op.get("m_bProportional"))
                .and_then(|v| v.boolean().ok())
                == Some(false),
            birth_times,
            speed: if id.starts_with("blood") {
                // Radial velocity adds to the velocity in the impact basis.
                operator(initializers, "C_INIT_CreateWithinSphereTransform")
                    .and_then(|op| pair(op, "m_fSpeedMin", "m_fSpeedMax"))
            } else if deagle_smoke {
                smoke_normal_speed(initializers)
            } else if spark {
                // Added along local X before the three noise components.
                sphere_velocity.map(|v| v.map(|xyz| xyz[0]))
            } else {
                speed.or_else(|| {
                    ring.and_then(|op| pair(op, "m_flInitialSpeedMin", "m_flInitialSpeedMax"))
                })
            },
            trail_time: collection_range(10).or_else(|| authored_range(10)),
            trail_time_bias: collection(10)
                .or_else(|| authored(10))
                .and_then(random_bias),
            tracer: tracer(initializers, operators, renderers).map(Box::new),
            rope: renderer
                .filter(|op| class(op) == "C_OP_RenderRopes")
                .and_then(|op| tracer_rope(graph, op, bloom?))
                .map(Box::new),
            spark: operator(emitters, "C_OP_InstantaneousEmitter")
                .filter(|_| spark)
                .and_then(|emitter| {
                    let limit = number(emitter, "m_nMaxEmittedPerFrame")?
                        .min(number(graph, "m_nMaxParticles")?);
                    let sphere = operator(initializers, "C_INIT_CreateWithinSphereTransform")?;
                    Some(ParticleSpark {
                        burst: float_range(emitter.get("m_nParticlesToEmit")?)?
                            .map(|count| count.min(limit)),
                        spawn_radius: number(sphere, "m_fRadiusMax")?,
                        trail_end: operator(operators, "C_OP_LerpScalar")
                            .filter(|op| number(op, "m_nFieldOutput") == Some(10.))
                            .and_then(|op| number(op, "m_flEndTime")),
                        trail_curve: animated_curve(10.),
                        layers: renderers
                            .iter()
                            .filter(|op| {
                                class(op) == "C_OP_RenderTrails"
                                    && !flag(op, "m_bOnlyRenderInEffectsBloomPass")
                            })
                            .map(|op| SparkLayer {
                                length_scale: number(op, "m_flLengthScale").unwrap_or(1.),
                                fade_in: number(op, "m_flLengthFadeInTime").unwrap_or(0.),
                                radius_scale: number(op, "m_flRadiusScale").unwrap_or(1.),
                                taper: number(op, "m_flRadiusTaper").unwrap_or(1.),
                                max_size: number(op, "m_flMaxSize"),
                            })
                            .collect(),
                    })
                }),
            trail: renderer.and_then(|op| {
                if class(op) != "C_OP_RenderTrails" {
                    return None;
                }
                let emitter = operator(emitters, "C_OP_InstantaneousEmitter")?;
                let requested = particle_count(number(emitter, "m_nParticlesToEmit")?);
                Some(ParticleTrail {
                    count: requested.min(count("m_nMaxParticles")?),
                    head_color: vector(op.get("m_vecHeadColorScale")?)?,
                    tail_color: vector(op.get("m_vecTailColorScale")?)?,
                    radius_taper: number(op, "m_flRadiusTaper")?,
                    min_length: number(op, "m_flMinLength").unwrap_or(0.),
                    time_ramp: ramp_rate(10).unwrap_or(0.),
                    pov_time_scale: pov_scale(10).unwrap_or(1.),
                    shared_time: collection(10).is_some(),
                    ring: ring
                        .filter(|op| flag(op, "m_bEvenDistribution"))
                        .and_then(|op| {
                            Some(TrailRing {
                                particles_per_orbit: float_range(op.get("m_flParticlesPerOrbit")?)?
                                    [0],
                                initial_radius: number(op, "m_flInitialRadius")?,
                                pitch_degrees: number(op, "m_flPitch").unwrap_or(0.),
                            })
                        }),
                    bloom_layers: renderers
                        .iter()
                        .filter(|op| {
                            class(op) == "C_OP_RenderTrails"
                                && flag(op, "m_bOnlyRenderInEffectsBloomPass")
                                && !flag(op, "m_bDisableOperator")
                        })
                        .map(|op| {
                            let color = |name| op.get(name).and_then(vector).unwrap_or([255.; 3]);
                            TrailBloomLayer {
                                flame: array(op, "m_vecTexturesInput")
                                    .first()
                                    .and_then(|layer| layer.get("m_hTexture"))
                                    .and_then(|path| path.string().ok())
                                    == super::MUZZLE_FLAME.strip_suffix("_c"),
                                head_color: color("m_vecHeadColorScale"),
                                tail_color: color("m_vecTailColorScale"),
                                tint: color("m_vecColorScale"),
                                overbright: number(op, "m_flOverbrightFactor").unwrap_or(1.),
                                radius_scale: number(op, "m_flRadiusScale").unwrap_or(1.),
                                taper: number(op, "m_flRadiusTaper").unwrap_or(1.),
                                lighten: lighten(op),
                            }
                        })
                        .collect(),
                })
            }),
            max_trail_length: renderer.and_then(|op| number(op, "m_flMaxLength")),
            overbright: renderer.and_then(|op| number(op, "m_flOverbrightFactor")),
            add_self: renderer.and_then(|op| number(op, "m_flAddSelfAmount")),
            motion_scale: renderer.and_then(motion_scale),
            muzzle_layer: renderer
                .and_then(|op| muzzle_layer(op, super::MUZZLE_RING))
                .map(MuzzleLayer::Ring)
                .or_else(|| {
                    muzzle_layer(bloom?, super::MUZZLE_BLOOM_STEAM).map(MuzzleLayer::BloomSteam)
                }),
            bloom_overbright: bloom.and_then(|op| number(op, "m_flOverbrightFactor")),
            bloom_alpha_scale: bloom.and_then(|op| number(op, "m_flAlphaScale")),
            bloom_lighten: bloom.map(lighten),
            render_tint: renderer
                .and_then(|op| op.get("m_vecColorScale"))
                .and_then(vector),
            distance_alpha: (id == "heLens")
                .then(|| {
                    let distance = operator(
                        array(graph, "m_PreEmissionOperators"),
                        "C_OP_DistanceBetweenCPsToCP",
                    )?;
                    let point = number(distance, "m_nOutputCP")?;
                    Some(DistanceAlpha {
                        input: pair(distance, "m_flInputMin", "m_flInputMax")?,
                        output: pair(distance, "m_flOutputMin", "m_flOutputMax")?,
                        curve: field(7)
                            .find(|value| number(value, "m_nControlPoint") == Some(point))
                            .and_then(curve)?,
                    })
                })
                .flatten(),
            fade_size: renderer.and_then(|op| pair(op, "m_flStartFadeSize", "m_flEndFadeSize")),
            light_radius_scale: light_renderer.and_then(|op| {
                number(op, "m_flRadiusMultiplier")
                    .or_else(|| number(op, "m_flRadiusScale"))
                    .or_else(|| number(op, "m_flLightRange"))
            }),
            light_color: light_renderer.and_then(|op| {
                op.get("m_vecColorScale")
                    .and_then(vector)
                    .or_else(|| op.get("m_ColorScale").and_then(vector))
            }),
            light_intensity: light_renderer.and_then(|op| {
                number(op, "m_flIntensity")
                    .or_else(|| number(op, "m_flBrightness"))
                    .or_else(|| number(op, "m_flAlphaScale"))
            }),
            initial_particles: count("m_nInitialParticles"),
            high_detail_burst: operator(emitters, "C_OP_InstantaneousEmitter").and_then(|op| {
                let amount = op.get("m_nParticlesToEmit")?;
                if amount.get("m_nType")?.string().ok()? != "PF_TYPE_PARTICLE_DETAIL_LEVEL" {
                    return None;
                }
                let requested = particle_count(number(amount, "m_flLOD2")?.round());
                Some(requested.min(count("m_nMaxParticles")?))
            }),
            max_particles: count("m_nMaxParticles"),
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "VPCF float counts truncate toward zero and saturate to the unsigned range"
)]
fn particle_count(value: f32) -> u32 {
    value as u32
}

/// Spritecard bakes each gradient in byte sRGB at i / 64. GPU filtering
/// then interpolates between adjacent texel centers in linear light.
fn gradient_bytes(gradient: &Kv3Value) -> Option<Vec<u8>> {
    let stops = array(gradient, "m_Stops")
        .iter()
        .map(|stop| Some((number(stop, "m_flPosition")?, vector(stop.get("m_Color")?)?)))
        .collect::<Option<Vec<_>>>()?;
    if stops.len() < 2 || !stops.array_windows().all(|[a, b]| a.0 < b.0) {
        return None;
    }
    let mut data = Vec::with_capacity(usize::from(GRADIENT_WIDTH) * 4);
    for i in 0..GRADIENT_WIDTH {
        let x = f32::from(i) / f32::from(GRADIENT_WIDTH);
        let hi = stops
            .partition_point(|(pos, _)| *pos < x)
            .clamp(1, stops.len() - 1);
        let (a, left) = stops[hi - 1];
        let (b, right) = stops[hi];
        let t = ((x - a) / (b - a)).clamp(0., 1.);
        for (lo, hi) in left.into_iter().zip(right) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "Spritecard truncates interpolated sRGB values to saturated bytes"
            )]
            data.push((lo + (hi - lo) * t) as u8);
        }
        data.push(255);
    }
    Some(data)
}

const GRADIENT_WIDTH: u16 = 64;

fn gradient_atlas(rows: Vec<Vec<u8>>) -> NativeTexture {
    NativeTexture {
        encoding: Encoding::Rgba8,
        linear: false,
        mips: vec![NativeMip {
            width: u32::from(GRADIENT_WIDTH),
            height: u32::try_from(rows.len()).expect("fixed sprite gradients fit the atlas height"),
            data: rows.into_iter().flatten().collect(),
        }],
    }
}

fn gradient_texture(gradient: &Kv3Value) -> Option<NativeTexture> {
    Some(gradient_atlas(vec![gradient_bytes(gradient)?]))
}

fn tracer_gradients(graph: &Kv3Value) -> Option<[NativeTexture; 2]> {
    let mut trails = array(graph, "m_Renderers")
        .iter()
        .filter(|op| class(op) == "C_OP_RenderTrails" && !flag(op, "m_bDisableOperator"));
    let mut next = || {
        let lookup = array(trails.next()?, "m_vecTexturesInput").get(1)?;
        gradient_texture(lookup.get("m_Gradient")?)
    };
    Some([next()?, next()?])
}

fn tracer_rope(graph: &Kv3Value, renderer: &Kv3Value, bloom: &Kv3Value) -> Option<ParticleRope> {
    fn input<'a>(ops: &'a [Kv3Value], label: &str, index: i64) -> Option<&'a Kv3Value> {
        ops.iter()
            .find(|op| class(op) == label && integer(op, "m_nOutputField") == Some(index))?
            .get("m_InputValue")
    }

    let pre = array(graph, "m_PreEmissionOperators");
    let distance = |cp| {
        pre.iter().find(|op| {
            class(op) == "C_OP_DistanceBetweenCPsToCP"
                && integer(op, "m_nOutputCP").unwrap_or(2) == cp
        })
    };
    let life = distance(2)?;
    let scale = distance(5)?;
    let distortion = operator(pre, "C_OP_SetSingleControlPointPosition")?
        .get("m_vecCP1Pos")?
        .get("m_FloatComponentX")?;
    let bounds = distortion.get("m_Curve")?;
    let initializers = array(graph, "m_Initializers");
    let alpha = input(initializers, "C_INIT_InitFloat", 16);
    let extra_u = input(initializers, "C_INIT_InitFloat", 39)?;
    let ops = array(graph, "m_Operators");
    let extra_v = input(ops, "C_OP_SetFloat", 40)?;
    let layers = array(renderer, "m_vecTexturesInput");
    let texture = layers.first()?.get("m_TextureControls")?;
    let noise = layers.get(1)?.get("m_TextureControls")?;
    // The noise transforms are single-valued random inputs.
    let controls = |layer: &Kv3Value, u, v| {
        Some([
            float_range(layer.get(u)?)?[0],
            float_range(layer.get(v)?)?[0],
        ])
    };
    let emitter = operator(array(graph, "m_Emitters"), "C_OP_InstantaneousEmitter")?;
    let path = operator(initializers, "C_INIT_CreateSequentialPathV2")?;
    let nodes = number(path, "m_flNumToAssign")?.min(number(emitter, "m_nParticlesToEmit")?);
    let subdivisions = u32::try_from(integer(renderer, "m_nMaxTesselation")?).ok()?;
    if !(2.0..=64.0).contains(&nodes) || !(1..=127).contains(&subdivisions) {
        return None;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "VPCF stores particle counts as floats bounded to 2..=64 above"
    )]
    let nodes = nodes as u32;
    Some(ParticleRope {
        nodes,
        subdivisions,
        world_size: number(renderer, "m_flTextureVWorldSize")?,
        scroll_rate: number(renderer, "m_flTextureVScrollRate")?,
        offset: number(renderer, "m_flTextureVOffset")?,
        texture_scale: controls(texture, "m_flFinalTextureScaleU", "m_flFinalTextureScaleV")?,
        texture_offset: controls(
            texture,
            "m_flFinalTextureOffsetU",
            "m_flFinalTextureOffsetV",
        )?,
        noise_scale: controls(noise, "m_flFinalTextureScaleU", "m_flFinalTextureScaleV")?,
        noise_offset: controls(noise, "m_flFinalTextureOffsetU", "m_flFinalTextureOffsetV")?,
        noise_u: float_range(extra_u)?,
        noise_v: curve(extra_v)?,
        distortion: curve(distortion)?,
        distortion_bounds: [
            scalar(array(bounds, "m_vDomainMins").get(1)?)?,
            scalar(array(bounds, "m_vDomainMaxs").get(1)?)?,
        ],
        life_distance: number(life, "m_flInputMax")?,
        max_life: number(life, "m_flOutputMax")?,
        scale_distance: number(scale, "m_flInputMax")?,
        min_scale: number(scale, "m_flOutputMin")?,
        // Only the SMG graph attenuates the first node and tints the bloom pass.
        node_alpha: alpha
            .and_then(|v| pair(v, "m_flOutput0", "m_flOutput1"))
            .unwrap_or([1.; 2]),
        bloom_tint: bloom
            .get("m_vecColorScale")
            .and_then(vector)
            .unwrap_or([255.; 3]),
    })
}

fn tracer(
    initializers: &[Kv3Value],
    operators: &[Kv3Value],
    renderers: &[Kv3Value],
) -> Option<ParticleTracer> {
    let fade = operator(operators, "C_OP_FadeAndKillForTracers")?;
    let distance = operator(operators, "C_OP_DistanceToTransform")?;
    let input_range = |op: &Kv3Value| {
        Some([
            number(op, "m_flInputMin").unwrap_or(0.),
            number(op, "m_flInputMax")?,
        ])
    };
    let cp3_scale = |field| {
        initializers.iter().find_map(|op| {
            let input = op.get("m_InputValue")?;
            (class(op) == "C_INIT_InitFloat"
                && integer(op, "m_nOutputField").unwrap_or(3) == field
                && integer(input, "m_nControlPoint") == Some(3)
                && input.get("m_nType")?.string().ok()? == "PF_TYPE_CONTROL_POINT_COMPONENT")
                .then(|| pair(input, "m_flOutput0", "m_flOutput1"))
                .flatten()
        })
    };
    let layer = |op: &Kv3Value| {
        let uv = array(op, "m_vecTexturesInput")
            .first()?
            .get("m_TextureControls")?;
        // The rifle graph stores its two fade bounds as decimal strings.
        let size = |key| {
            number(op, key).or_else(|| {
                op.get(key)?
                    .string()
                    .ok()?
                    .parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite())
            })
        };
        Some(TracerLayer {
            radius_scale: number(op, "m_flRadiusScale")?,
            length_fade_in: number(op, "m_flLengthFadeInTime")?,
            size: pair(op, "m_flMinSize", "m_flMaxSize")?,
            fade_size: size("m_flStartFadeSize")
                .zip(size("m_flEndFadeSize"))
                .map(|(a, b)| [a, b]),
            texture_scale: pair(uv, "m_flFinalTextureScaleU", "m_flFinalTextureScaleV")?,
            texture_offset: pair(uv, "m_flFinalTextureOffsetU", "m_flFinalTextureOffsetV")?,
        })
    };
    let mut trails = renderers
        .iter()
        .filter(|op| class(op) == "C_OP_RenderTrails" && !flag(op, "m_bDisableOperator"));
    Some(ParticleTracer {
        fade_in: pair(fade, "m_flStartFadeInTime", "m_flEndFadeInTime")?,
        fade_out_start: number(fade, "m_flStartFadeOutTime")?,
        // SCAR-20 has no view-dependent trail length initializer.
        time_scale: cp3_scale(10).unwrap_or([1.; 2]),
        radius_scale: cp3_scale(3).unwrap_or([1.; 2]),
        distance: input_range(distance)?,
        distance_scale: pair(distance, "m_flOutputMin", "m_flOutputMax")?,
        lifetime_distance: operator(initializers, "C_INIT_DistanceToCPInit").and_then(input_range),
        layers: [layer(trails.next()?)?, layer(trails.next()?)?],
    })
}

/// `C_INIT_VelocityFromNormal` uses the normal after the particle-number
/// initializer has scaled its magnitude. The three components share a scale.
fn smoke_normal_speed(initializers: &[Kv3Value]) -> Option<ParticleRange> {
    let input = initializers
        .iter()
        .find(|op| class(op) == "C_INIT_InitVec" && number(op, "m_nOutputField") == Some(21.))?
        .get("m_InputValue")?;
    let scale = vectors(input, "m_vInterpOutput0", "m_vInterpOutput1")?;
    let normal = operator(initializers, "C_INIT_VelocityFromNormal")?;
    let speed = pair(normal, "m_fSpeedMin", "m_fSpeedMax")?;
    Some(std::array::from_fn(|i| scale[i][0] * speed[i]))
}

fn array<'a>(value: &'a Kv3Value, key: &str) -> &'a [Kv3Value] {
    value
        .get(key)
        .and_then(|v| v.array().ok())
        .unwrap_or_default()
}

fn class(operator: &Kv3Value) -> &str {
    operator
        .get("_class")
        .and_then(|v| v.string().ok())
        .unwrap_or_default()
}

fn flag(value: &Kv3Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(|v| v.boolean().ok())
        .unwrap_or_default()
}

fn operator<'a>(operations: &'a [Kv3Value], name: &str) -> Option<&'a Kv3Value> {
    operations
        .iter()
        .find(|op| class(op) == name && !flag(op, "m_bDisableOperator"))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "VPCF fields use finite single precision"
)]
fn scalar(value: &Kv3Value) -> Option<f32> {
    let scalar = match value.get("m_nType").and_then(|v| v.string().ok()) {
        Some("PF_TYPE_LITERAL") => value.get("m_flLiteralValue")?.float().ok()?,
        None => value.float().ok()?,
        _ => return None,
    } as f32;
    scalar.is_finite().then_some(scalar)
}

fn number(value: &Kv3Value, key: &str) -> Option<f32> {
    scalar(value.get(key)?)
}

fn integer(value: &Kv3Value, key: &str) -> Option<i64> {
    value.get(key)?.integer().ok()
}

fn pair(value: &Kv3Value, min: &str, max: &str) -> Option<ParticleRange> {
    Some([number(value, min)?, number(value, max)?])
}

fn float_range(value: &Kv3Value) -> Option<ParticleRange> {
    match value.get("m_nType").and_then(|v| v.string().ok()) {
        Some("PF_TYPE_RANDOM_UNIFORM" | "PF_TYPE_RANDOM_BIASED") => {
            pair(value, "m_flRandomMin", "m_flRandomMax")
        }
        _ => scalar(value).map(|n| [n; 2]),
    }
}

fn random_bias(value: &Kv3Value) -> Option<ParticleBias> {
    if value.get("m_nType")?.string().ok()? != "PF_TYPE_RANDOM_BIASED" {
        return None;
    }
    let parameter = number(value, "m_flBiasParameter")?.clamp(-1., 1.);
    match value.get("m_nBiasType")?.string().ok()? {
        "PF_BIAS_TYPE_STANDARD" => Some(ParticleBias::Standard(parameter)),
        "PF_BIAS_TYPE_EXPONENTIAL" => Some(ParticleBias::Exponential(parameter)),
        _ => None,
    }
}

fn vector(value: &Kv3Value) -> Option<ParticleVector> {
    let value = value
        .get("m_LiteralColor")
        .filter(|_| {
            value.get("m_nType").and_then(|v| v.string().ok()) == Some("PVEC_TYPE_LITERAL_COLOR")
        })
        .or_else(|| {
            value.get("m_vLiteralValue").filter(|_| {
                value.get("m_nType").and_then(|v| v.string().ok()) == Some("PVEC_TYPE_LITERAL")
            })
        })
        .unwrap_or(value);
    let [x, y, z] = value.array().ok()?.first_chunk::<3>()?;
    Some([scalar(x)?, scalar(y)?, scalar(z)?])
}

fn vectors(value: &Kv3Value, min: &str, max: &str) -> Option<[ParticleVector; 2]> {
    let min = value.get(min).and_then(vector);
    let max = value.get(max).and_then(vector);
    min.or(max)?;
    Some([min.unwrap_or_default(), max.unwrap_or_default()])
}

fn curve(value: &Kv3Value) -> Option<ParticleCurve> {
    let knots = array(value.get("m_Curve")?, "m_spline")
        .iter()
        .map(|knot| {
            Some([
                number(knot, "x")?,
                number(knot, "y")?,
                number(knot, "m_flSlopeIncoming").unwrap_or(0.0),
                number(knot, "m_flSlopeOutgoing").unwrap_or(0.0),
            ])
        })
        .collect::<Option<Vec<_>>>()?;
    (knots.len() >= 2 && knots.len() <= 64 && knots.array_windows().all(|[a, b]| a[0] < b[0]))
        .then_some(knots)
}
