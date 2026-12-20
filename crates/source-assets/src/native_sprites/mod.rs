//! Direct in-memory CS2 utility, combat, decal, HUD, noise, and particle-profile loader.
//!
//! Reads animated sprite sheets (`SHEET` metadata + GPU-ready BC/RGBA mips), world decals,
//! 3D Worley-Perlin smoke noise, 2D blue noise, `SNAP` inferno fire templates, and `.vpcf_c`
//! KV3 particle graphs directly from `pak01_dir.vpk` (and optional `core/pak01_dir.vpk`)
//! with zero intermediate `.vspr` binary container serialization.
//!
//! The compiled `SHEET` layout follows Source 2 Viewer v21.1, `Texture.GetSpriteSheetData`.
//! Frame durations are relative display times. UVs are normalized, with V growing down.
//! The unclipped rectangle positions the frame on its particle; only its cropped region has image data.

mod casings;
mod loader;
mod noise;
mod particles;
mod sheet;
pub(crate) use sheet::read_sequences;
mod snapshot;

#[cfg(test)]
mod tests;

pub use casings::{NativeCasingEvent, NativeCasingMaterial, NativeCasingModel, NativeCasings};
pub use noise::{
    NativeNoiseTexture2d, NativeNoiseVolume3d, generate_procedural_blue_noise_2d,
    generate_procedural_smoke_noise_3d,
};
pub use particles::{
    DistanceAlpha, MotionScale, MuzzleLayer, ParticleBias, ParticleCurve, ParticleProfile,
    ParticleProfiles, ParticleRange, ParticleRope, ParticleSpark, ParticleTracer, ParticleTrail,
    ParticleVector, ScreenHitWarp, SparkLayer, TracerLayer, TrailBloomLayer, TrailRing,
};
pub use snapshot::NativeFireTemplate;

use serde::{Deserialize, Serialize};

use crate::{
    Cs2AssetStore, Encoding, NativeMip, NativeTexture, Result, SourceAssetError, VpkArchive,
    VtexEncoding, decode_vtex_mip_chain,
    vtex::{decode_vtex_atlas_chain, decode_vtex_linear_chain},
};

use loader::{
    invalid_texture, read_bc7_texture, read_blood_atlas, read_blue_noise, read_core_sprite,
    read_moving_sheet, read_png_texture, read_rgba_texture, read_sheet, read_smoke_noise,
    texture_from_vtex_mips,
};

const FIRE_TEXTURE: &str = "materials/particle/fire_small_sim/fire_small_sim_b.vtex_c";
const MOLOTOV_CENTER_TEXTURE: &str = "materials/particle/fire_small_sim/fire_small_sim_a.vtex_c";
const MOLOTOV_OUTLINE_TEXTURE: &str =
    "materials/particle/fire_small_sim/fire_small_sim_b_desat.vtex_c";
const INCENDIARY_OUTLINE_TEXTURE: &str =
    "materials/particle/fire_small_sim/fire_small_sim_a_v02.vtex_c";
const INCENDIARY_GAS_TEXTURE: &str = "materials/particle/fire_gas/fire_gas_batch_a_v2.vtex_c";
const INCENDIARY_SPARKS: &str = "materials/particle/sparks/sparks_burst.vtex_c";
const INCENDIARY_SURFACE: &str = "materials/particle/fire_onsurface/fire_onsurface.vtex_c";
const IMPACT_FLECKS: &str = "materials/particle/impact/fleks.vtex_c";
const CT_IGNITION_BURST: &str = "materials/particle/fire_gas/fire_gas_batch_b_top_v2.vtex_c";
const FIRE_MOTION: &str = "materials/particle/fire_small_sim/fire_small_sim_b_mv.vtex_c";
const MOLOTOV_CENTER_MOTION: &str = "materials/particle/fire_small_sim/fire_small_sim_a_mv.vtex_c";
const INCENDIARY_OUTLINE_MOTION: &str =
    "materials/particle/fire_small_sim/fire_small_sim_a_v02_mv.vtex_c";
const INCENDIARY_GAS_MOTION: &str = "materials/particle/fire_gas/fire_gas_batch_a_mv_v2.vtex_c";
const INCENDIARY_SPARKS_MOTION: &str = "materials/particle/sparks/sparks_burst_mv.vtex_c";
const CT_IGNITION_BURST_MOTION: &str =
    "materials/particle/fire_gas/fire_gas_batch_b_top_mv_v2.vtex_c";
const HE_FLARE_TEXTURE: &str = "materials/particle/particle_flares/particle_flare_001.vtex_c";
const HE_LENS_TEXTURE: &str = "materials/particle/particle_anamorphic_lens.vtex_c";
const HE_FIREBALL_SMOKE: &str =
    "materials/particle/explosion_fireballs/smoke/explosion_fireball_01_smoke.vtex_c";
const HE_FIREBALL_HEAT: &str =
    "materials/particle/explosion_fireballs/heat/explosion_fireball_01_heat.vtex_c";
const HE_FIREBALL_FLAME: &str =
    "materials/particle/explosion_fireballs/flame/explosion_fireball_01_flame.vtex_c";

const SMOKE_NOISE: &str = "materials/dev/noise/worley_perlin_z0000_tga_37c9ebc1.vtex_c";
const FIRE_NOISE: &str = "materials/dev/fire.vtex_c";

const SCOPE_CIRCLE: &str = "panorama/images/hud/scope/scope_circle_png.vtex_c";
const SCOPE_LENS: &str = "panorama/images/hud/scope/scope_lens_tga.vtex_c";
const SCOPE_LINE_BLUR: &str = "panorama/images/hud/scope/scope_line_blur_tga.vtex_c";
const TRACER_TEXTURE: &str = "materials/effects/spark.vtex_c";
const TRACER_ROPE: &str = "materials/particle/effects/bullet_tracer_seq.vtex_c";
const TRACER_TINTABLE: &str = "materials/particle/effects/bullet_tracer_tintable.vtex_c";
const TRACER_MACHINE_BLOOM: &str = "materials/de_mirage/effects/bullet_tracer.vtex_c";
const TRACER_NOISE: &str = "materials/particle/effects/sparse_noise_tiled_normal.vtex_c";
const TRACER_SIMPLEX: &str = "materials/particle/effects/simplex_noise_tiled_normal.vtex_c";
const TRACER_WORLEY: &str = "materials/particle/effects/worley_noise_tiled_normal.vtex_c";
const MOLOTOV_SCORCH: &str = "materials/decaltests/molotovscorch_tga_1dd246a4.vtex_c";
const HE_SCORCH: &str = "materials/decals/scorch1_color_tga_46cbff9b.vtex_c";
// Row-major: droplets, spray, broad arterial fan, narrow secondary streak.
const BLOOD_DECAL_ALBEDO: [&str; 4] = [
    "materials/decals/blood/blood_decals_10_color.0_tga_f846d93.vtex_c",
    "materials/decals/blood/blood_decals_10_color.1_tga_473340ca.vtex_c",
    "materials/decals/blood/blood_decals_15_color.14_tga_a2ac80f6.vtex_c",
    "materials/decals/blood/blood_decals_10_color.31_tga_efc17ee3.vtex_c",
];
const BLOOD_DECAL_NORMAL: [&str; 4] = [
    "materials/decals/blood/blood_decals_10_normal_blr.0_tga_ca3f9afa.vtex_c",
    "materials/decals/blood/blood_decals_10_normal_blr.1_tga_faf352d.vtex_c",
    "materials/decals/blood/blood_decals_15_normal_blr.14_tga_dcce3b84.vtex_c",
    "materials/decals/blood/blood_decals_10_normal_blr.31_tga_9e8c83e6.vtex_c",
];
const CONCRETE_DECAL: &str =
    "materials/decals/concrete/bullethole_concrete_1_color_psd_5d8baebd.vtex_c";
const WOOD_DECAL: &str = "materials/decals/wood/shot1_color_tga_cca04ada.vtex_c";
const METAL_DECAL: &str = "materials/decals/metal/bullethole_metal_1_color_psd_dd6383dc.vtex_c";
const C4_LED: &str = "materials/effects/yellowflare.vtex_c";
const C4_COOKIE: &str = "materials/effects/c4_bomb_led_cookie.vtex_c";

const FLASH_SPRITE: &str = "materials/particle/particle_flares/aircraft_blue.vtex_c";
const MUZZLE_RING: &str = "materials/particle/particle_ring_wave_8.vtex";
const MUZZLE_BLOOM_STEAM: &str = "materials/particle/simulated/steam/wispy_steam_burst.vtex";
const MUZZLE_FIRE: &str = "materials/particle/fire_gas/fire_gas_batch_b_top.vtex_c";
const MUZZLE_FLAME: &str = "materials/particle/flames/flame_omni.vtex_c";
const MUZZLE_ALTERNATE: &str = "materials/particle/simulated/steam/wispy_steam_burst_b.vtex_c";
const MIST_MOTION: &str = "materials/particle/simulated/steam/wispy_steam_burst_b_mv.vtex_c";
const MUZZLE_BEAM: &str = "materials/particle/simulated/steam/wispy_steam_set.vtex_c";
const MUZZLE_SMOKE: &str = "materials/particle/smoke/smokeburst/smokeloop_i_0_sc_hardedge.vtex_c";
const IMPACT_SPARK: &str = "materials/particle/sparks/sparks.vtex_c";
const IMPACT_DUST: &str = "materials/particle/smoke/smokeburst/smokeloop_i_0_sc.vtex_c";
const SCREEN_BLOOD: &str = "materials/decals/blood/blood_particle_splatter.vtex_c";
const SCREEN_GLOW: &str = "materials/particles/light_flare/light_glow_01.vtex_c";
const BLOOD_SPRAY: &str = "materials/particle/fluids/blood/blood_spray_multi.vtex_c";
const BLOOD_TRAIL_LOW: &str = "materials/particle/fluids/blood/blood_spray_low.vtex_c";
const BLOOD_TRAIL_MED: &str = "materials/particle/fluids/blood/blood_spray_med.vtex_c";
const BLOOD_TRAIL_HIGH: &str = "materials/particle/fluids/blood/blood_spray_high.vtex_c";
const BLOOD_TRAIL_LOW_MOTION: &str = "materials/particle/fluids/blood/blood_spray_low_mv.vtex_c";
const BLOOD_TRAIL_MED_MOTION: &str = "materials/particle/fluids/blood/blood_spray_med_mv.vtex_c";
const BLOOD_TRAIL_HIGH_MOTION: &str = "materials/particle/fluids/blood/blood_spray_high_mv.vtex_c";
const BLOOD_TOP: &str = "materials/particle/fluids/blood/blood_spray_top.vtex_c";
const BLOOD_TOP_MOTION: &str = "materials/particle/fluids/blood/blood_spray_top_mv.vtex_c";
const BLOOD_CORE: &str = "materials/particle/smoke/static/static_smoke.vtex_c";
const BLOOD_GAUSSIAN: &str = "materials/particle/tile/tile_noise_gaussian.vtex";
const BLOOD_BREAKUP_TILE: &str =
    "materials/particle/smoke_wisp_breakup_01/smoke_wisp_breakup_01_tile.vtex";

const FIRE_EDGE_SNAP: &str = "particles/inferno_fx/fire_edge.vsnap_c";
const FIRE_FILLER_SNAP: &str = "particles/inferno_fx/fire_filler.vsnap_c";

const FLARE_EDGE: u32 = 512;
const SQUARE_ATLAS_EDGE: u32 = 1024;
const ATLAS_EDGE: u32 = 2048;

fn distortion_texture(package: &VpkArchive, path: &str) -> Result<NativeTexture> {
    let chain = decode_vtex_mip_chain(&package.read(path)?, u32::MAX)?;
    Ok(texture_from_vtex_mips(
        Encoding::of_vtex(chain.encoding),
        chain.mips,
    ))
}

/// One timed frame inside a [`NativeSpriteSequence`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSpriteFrame {
    /// Relative display time of this frame within its sequence.
    pub duration: f32,
    /// Normalized `[u_min, v_min, u_max, v_max]` of the cropped pixel region (V grows down).
    pub cropped: [f32; 4],
    /// Normalized `[u_min, v_min, u_max, v_max]` of the unclipped frame rectangle.
    pub uncropped: [f32; 4],
}

/// One authored animation sequence inside a [`NativeSpriteSheet`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSpriteSequence {
    pub id: u32,
    pub clamp: bool,
    pub total_time: f32,
    pub frames: Vec<NativeSpriteFrame>,
}

/// Animated CS2 particle sprite sheet with its GPU-ready texture and compiled `SHEET` sequences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSpriteSheet {
    pub texture: NativeTexture,
    pub sequences: Vec<NativeSpriteSequence>,
}

impl NativeSpriteSheet {
    /// Width of the top mip level in pixels.
    pub fn width(&self) -> u32 {
        self.texture.mips.first().map_or(0, |mip| mip.width)
    }

    /// Height of the top mip level in pixels.
    pub fn height(&self) -> u32 {
        self.texture.mips.first().map_or(0, |mip| mip.height)
    }

    /// Finds an authored sequence by its Source 2 sequence id.
    pub fn sequence(&self, id: u32) -> Option<&NativeSpriteSequence> {
        self.sequences.iter().find(|seq| seq.id == id)
    }

    /// Total frame count across all sequences in this sheet.
    pub fn total_frames(&self) -> usize {
        self.sequences.iter().map(|seq| seq.frames.len()).sum()
    }
}

/// Linear motion vectors have their own frame table and a signed displacement
/// in the UV coordinates of the color sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSpriteMotion {
    pub sheet: NativeSpriteSheet,
    pub uv_scale: [f32; 2],
}

/// Complete in-memory CS2 utility, combat, decal, HUD, noise, and particle-profile pack
/// for `vibe-cs-renderer`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeUtilitySprites {
    // Inferno / Molotov / Incendiary animated sprite sheets.
    pub fire: NativeSpriteSheet,
    pub fire_motion: NativeSpriteMotion,
    pub molotov_outline: NativeSpriteSheet,
    pub incendiary_outline: NativeSpriteSheet,
    pub incendiary_outline_motion: NativeSpriteMotion,
    pub molotov_center: NativeSpriteSheet,
    pub molotov_center_motion: NativeSpriteMotion,
    pub incendiary_gas: NativeSpriteSheet,
    pub incendiary_gas_motion: NativeSpriteMotion,
    pub incendiary_sparks: NativeSpriteSheet,
    pub incendiary_sparks_motion: NativeSpriteMotion,
    pub incendiary_surface: NativeSpriteSheet,
    pub ct_ignition_burst: NativeSpriteSheet,
    pub ct_ignition_burst_motion: NativeSpriteMotion,
    pub impact_flecks: NativeSpriteSheet,

    // HE Grenade & Flashbang textures and fireball sprite sheets.
    pub he_flare: NativeTexture,
    pub he_lens: NativeTexture,
    pub he_fireball_smoke: NativeSpriteSheet,
    pub he_fireball_heat: NativeSpriteSheet,
    pub he_fireball_flame: NativeSpriteSheet,
    pub flash_sprite: Option<NativeTexture>,

    // Combat & weapon animated sprite sheets.
    pub muzzle_fire: NativeSpriteSheet,
    pub muzzle_ring: Option<NativeTexture>,
    pub muzzle_bloom_steam: NativeSpriteSheet,
    pub muzzle_flame: NativeSpriteSheet,
    pub muzzle_alternate: NativeSpriteSheet,
    pub muzzle_beam: NativeSpriteSheet,
    pub muzzle_smoke: NativeSpriteSheet,
    pub impact_spark: NativeSpriteSheet,
    pub impact_dust: NativeSpriteSheet,
    pub blood_spray: NativeSpriteSheet,
    pub blood_trail_low: NativeSpriteSheet,
    pub blood_trail_low_motion: NativeSpriteMotion,
    pub blood_trail_med: NativeSpriteSheet,
    pub blood_trail_med_motion: NativeSpriteMotion,
    pub blood_trail_high: NativeSpriteSheet,
    pub blood_trail_high_motion: NativeSpriteMotion,
    pub blood_top: NativeSpriteSheet,
    pub blood_top_motion: NativeSpriteMotion,
    pub blood_mist_motion: NativeSpriteMotion,
    /// Auxiliary spritecard layers used by the blood impact VPCFs.
    pub blood_gaussian: NativeTexture,
    pub blood_breakup_tile: NativeTexture,
    pub blood_gradients: NativeTexture,
    pub blood_core: NativeSpriteSheet,
    pub screen_blood: NativeSpriteSheet,
    pub screen_glow: Option<NativeSpriteSheet>,

    // World decals, tracers, C4 glow, and sniper scope HUD textures.
    pub scope_circle: NativeTexture,
    pub scope_lens: NativeTexture,
    pub scope_line_blur: NativeTexture,
    pub tracer: NativeTexture,
    /// The two RenderTrails layers use separate 64-texel color lookups.
    pub tracer_gradients: [NativeTexture; 2],
    pub tracer_rope: NativeTexture,
    pub tracer_tintable: NativeTexture,
    pub tracer_machine_bloom: NativeTexture,
    pub tracer_noise: NativeTexture,
    pub tracer_simplex: NativeTexture,
    pub tracer_worley: NativeTexture,
    pub molotov_scorch: NativeTexture,
    pub he_scorch: NativeTexture,
    pub blood_decal_albedo: NativeTexture,
    pub blood_decal_normal: NativeTexture,
    pub concrete_decal: NativeTexture,
    pub wood_decal: NativeTexture,
    pub metal_decal: NativeTexture,
    pub c4_led: NativeTexture,
    pub c4_cookie: NativeTexture,

    // Volumetric 3D Worley-Perlin smoke noise (RG8).
    pub smoke_noise_3d: NativeNoiseVolume3d,
    /// Linear fire environment mask. The fuel edge and scorch use R and B.
    pub fire_noise: NativeTexture,
    /// Linear RGBA8888 resolve dither, absent without the core texture.
    pub blue_noise: Option<NativeMip>,

    // Inferno SNAP fire particle site layouts.
    pub fire_edge: NativeFireTemplate,
    pub fire_filler: NativeFireTemplate,

    // Authored .vpcf_c KV3 particle profiles.
    pub particles: ParticleProfiles,
    pub casings: NativeCasings,
}

impl Cs2AssetStore {
    /// Loads all CS2 utility/combat sprite sheets, decals, HUD scope textures, 3D Worley-Perlin
    /// smoke noise, 2D blue noise, `SNAP` inferno templates, and `.vpcf_c` particle profiles
    /// directly into memory for `vibe-cs-renderer`.
    pub fn load_native_utility_sprites(&self) -> Result<NativeUtilitySprites> {
        let package = self
            .package()
            .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".into()))?;
        let core = self
            .engine_package_path()?
            .map(VpkArchive::open)
            .transpose()?;

        let (fire, fire_motion) =
            read_moving_sheet(&package, FIRE_TEXTURE, FIRE_MOTION, ATLAS_EDGE)?;
        let molotov_outline = read_sheet(&package, MOLOTOV_OUTLINE_TEXTURE, ATLAS_EDGE, 1)?;
        let (incendiary_outline, incendiary_outline_motion) = read_moving_sheet(
            &package,
            INCENDIARY_OUTLINE_TEXTURE,
            INCENDIARY_OUTLINE_MOTION,
            SQUARE_ATLAS_EDGE,
        )?;
        let (molotov_center, molotov_center_motion) = read_moving_sheet(
            &package,
            MOLOTOV_CENTER_TEXTURE,
            MOLOTOV_CENTER_MOTION,
            SQUARE_ATLAS_EDGE,
        )?;
        let (incendiary_gas, incendiary_gas_motion) = read_moving_sheet(
            &package,
            INCENDIARY_GAS_TEXTURE,
            INCENDIARY_GAS_MOTION,
            ATLAS_EDGE,
        )?;
        let (incendiary_sparks, incendiary_sparks_motion) = read_moving_sheet(
            &package,
            INCENDIARY_SPARKS,
            INCENDIARY_SPARKS_MOTION,
            ATLAS_EDGE,
        )?;
        let incendiary_surface = read_sheet(&package, INCENDIARY_SURFACE, SQUARE_ATLAS_EDGE, 1)?;
        let impact_flecks = read_sheet(&package, IMPACT_FLECKS, SQUARE_ATLAS_EDGE, 4)?;
        let (ct_ignition_burst, ct_ignition_burst_motion) = read_moving_sheet(
            &package,
            CT_IGNITION_BURST,
            CT_IGNITION_BURST_MOTION,
            SQUARE_ATLAS_EDGE,
        )?;

        let flare = decode_vtex_mip_chain(&package.read(HE_FLARE_TEXTURE)?, FLARE_EDGE)?;
        if flare.encoding != VtexEncoding::Bc3 || flare.mips.len() != 1 {
            return Err(invalid_texture("expected a single-level BC3 HE flare"));
        }
        let he_flare = texture_from_vtex_mips(Encoding::Bc3, flare.mips);

        let lens = decode_vtex_atlas_chain(&package.read(HE_LENS_TEXTURE)?, FLARE_EDGE)?;
        let lens_encoding = Encoding::of_vtex(lens.encoding);
        if !matches!(lens_encoding, Encoding::Bc3 | Encoding::Rgba8) {
            return Err(invalid_texture("expected a BC3 or RGBA8 HE lens"));
        }
        let he_lens = texture_from_vtex_mips(lens_encoding, lens.mips.into_iter().take(1));

        let he_fireball_smoke = read_sheet(&package, HE_FIREBALL_SMOKE, SQUARE_ATLAS_EDGE, 1)?;
        let he_fireball_heat = read_sheet(&package, HE_FIREBALL_HEAT, FLARE_EDGE, 1)?;
        let he_fireball_flame = read_sheet(&package, HE_FIREBALL_FLAME, FLARE_EDGE, 1)?;

        let flash_sprite = read_core_sprite(core.as_ref(), FLASH_SPRITE)?;
        let muzzle_ring = read_core_sprite(core.as_ref(), &format!("{MUZZLE_RING}_c"))?;
        // The SMG's second layer only draws to quarter-resolution bloom.
        // Even the lowest mip gives each card 64 texels across.
        let muzzle_bloom_steam = read_sheet(
            &package,
            &format!("{MUZZLE_BLOOM_STEAM}_c"),
            SQUARE_ATLAS_EDGE,
            1,
        )?;

        // Each uncropped flame spans only ~184 texels in this atlas. The
        // smaller mip loses the curls when a POV flash fills ~170 pixels.
        let muzzle_fire = read_sheet(&package, MUZZLE_FIRE, 4096, 1)?;
        let muzzle_flame = read_sheet(&package, MUZZLE_FLAME, SQUARE_ATLAS_EDGE, 1)?;
        let (muzzle_alternate, blood_mist_motion) =
            read_moving_sheet(&package, MUZZLE_ALTERNATE, MIST_MOTION, 4096)?;
        let muzzle_beam = read_sheet(&package, MUZZLE_BEAM, 4096, 1)?;
        let muzzle_smoke = read_sheet(&package, MUZZLE_SMOKE, SQUARE_ATLAS_EDGE, 2)?;
        // The second RenderTrails layer samples sequence four through the
        // full mip chain, including the two smaller levels on narrow trails.
        let impact_spark = read_sheet(&package, IMPACT_SPARK, 256, 1)?;
        let impact_dust = read_sheet(&package, IMPACT_DUST, SQUARE_ATLAS_EDGE, 2)?;
        let screen_blood = read_sheet(&package, SCREEN_BLOOD, SQUARE_ATLAS_EDGE, 1)?;
        let screen_glow = core
            .as_ref()
            .map(|archive| read_sheet(archive, SCREEN_GLOW, 128, 1))
            .transpose()?;
        let blood_spray = read_sheet(&package, BLOOD_SPRAY, 4096, 2)?;
        let (blood_trail_low, blood_trail_low_motion) = read_moving_sheet(
            &package,
            BLOOD_TRAIL_LOW,
            BLOOD_TRAIL_LOW_MOTION,
            ATLAS_EDGE,
        )?;
        let (blood_trail_med, blood_trail_med_motion) = read_moving_sheet(
            &package,
            BLOOD_TRAIL_MED,
            BLOOD_TRAIL_MED_MOTION,
            ATLAS_EDGE,
        )?;
        let (blood_trail_high, blood_trail_high_motion) = read_moving_sheet(
            &package,
            BLOOD_TRAIL_HIGH,
            BLOOD_TRAIL_HIGH_MOTION,
            ATLAS_EDGE,
        )?;
        let (blood_top, blood_top_motion) =
            read_moving_sheet(&package, BLOOD_TOP, BLOOD_TOP_MOTION, ATLAS_EDGE)?;
        let blood_core = read_sheet(&package, BLOOD_CORE, SQUARE_ATLAS_EDGE, 1)?;
        let blood_gaussian = distortion_texture(&package, BLOOD_GAUSSIAN)?;
        let blood_breakup_tile = distortion_texture(&package, BLOOD_BREAKUP_TILE)?;

        let scope_circle = read_png_texture(&package, SCOPE_CIRCLE)?;
        let scope_lens = read_rgba_texture(&package, SCOPE_LENS)?;
        let scope_line_blur = read_rgba_texture(&package, SCOPE_LINE_BLUR)?;
        let tracer = read_rgba_texture(&package, TRACER_TEXTURE)?;
        let tracer_rope = read_rgba_texture(&package, TRACER_ROPE)?;
        let tracer_tintable = read_rgba_texture(&package, TRACER_TINTABLE)?;
        let tracer_machine_bloom = read_rgba_texture(&package, TRACER_MACHINE_BLOOM)?;
        let molotov_scorch = read_bc7_texture(&package, MOLOTOV_SCORCH, u32::MAX)?;
        let he_scorch = read_bc7_texture(&package, HE_SCORCH, u32::MAX)?;
        let blood_decal_albedo = read_blood_atlas(&package, BLOOD_DECAL_ALBEDO)?;
        let blood_decal_normal = read_blood_atlas(&package, BLOOD_DECAL_NORMAL)?;
        let concrete_decal = read_bc7_texture(&package, CONCRETE_DECAL, 64)?;
        let wood_decal = read_bc7_texture(&package, WOOD_DECAL, u32::MAX)?;
        let metal_decal = read_bc7_texture(&package, METAL_DECAL, u32::MAX)?;
        let c4_led = read_rgba_texture(&package, C4_LED)?;
        let c4_cookie = read_rgba_texture(&package, C4_COOKIE)?;

        let smoke_noise_3d = read_smoke_noise(&package.read(SMOKE_NOISE)?)?;
        // Spritecard samples these BC1 layers through an sRGB view, then
        // converts the filtered value back to sRGB for the signed RG offset.
        let distortion = |path: &str| -> Result<NativeTexture> {
            let noise = decode_vtex_mip_chain(&package.read(path)?, u32::MAX)?;
            Ok(texture_from_vtex_mips(
                Encoding::of_vtex(noise.encoding),
                noise.mips,
            ))
        };
        let tracer_noise = distortion(TRACER_NOISE)?;
        let tracer_simplex = distortion(TRACER_SIMPLEX)?;
        let tracer_worley = distortion(TRACER_WORLEY)?;
        let noise = decode_vtex_linear_chain(&package.read(FIRE_NOISE)?, u32::MAX)?;
        let mut fire_noise = texture_from_vtex_mips(Encoding::of_vtex(noise.encoding), noise.mips);
        fire_noise.linear = true;
        let blue_noise = read_blue_noise(core.as_ref())?;

        let fire_edge = snapshot::read_fire_template(&package.read(FIRE_EDGE_SNAP)?, false)?;
        let fire_filler = snapshot::read_fire_template(&package.read(FIRE_FILLER_SNAP)?, true)?;

        let (particles, casings, gradients) = ParticleProfiles::read(&package)?;

        Ok(NativeUtilitySprites {
            fire,
            fire_motion,
            molotov_outline,
            incendiary_outline,
            incendiary_outline_motion,
            molotov_center,
            molotov_center_motion,
            incendiary_gas,
            incendiary_gas_motion,
            incendiary_sparks,
            incendiary_sparks_motion,
            incendiary_surface,
            ct_ignition_burst,
            ct_ignition_burst_motion,
            impact_flecks,
            he_flare,
            he_lens,
            he_fireball_smoke,
            he_fireball_heat,
            he_fireball_flame,
            flash_sprite,
            muzzle_fire,
            muzzle_ring,
            muzzle_bloom_steam,
            muzzle_flame,
            muzzle_alternate,
            muzzle_beam,
            muzzle_smoke,
            impact_spark,
            impact_dust,
            blood_spray,
            blood_trail_low,
            blood_trail_low_motion,
            blood_trail_med,
            blood_trail_med_motion,
            blood_trail_high,
            blood_trail_high_motion,
            blood_top,
            blood_top_motion,
            blood_mist_motion,
            blood_gaussian,
            blood_breakup_tile,
            blood_gradients: gradients.blood,
            blood_core,
            screen_blood,
            screen_glow,
            scope_circle,
            scope_lens,
            scope_line_blur,
            tracer,
            tracer_gradients: gradients.tracer,
            tracer_rope,
            tracer_tintable,
            tracer_machine_bloom,
            tracer_noise,
            tracer_simplex,
            tracer_worley,
            molotov_scorch,
            he_scorch,
            blood_decal_albedo,
            blood_decal_normal,
            concrete_decal,
            wood_decal,
            metal_decal,
            c4_led,
            c4_cookie,
            smoke_noise_3d,
            fire_noise,
            blue_noise,
            fire_edge,
            fire_filler,
            particles,
            casings,
        })
    }
}
