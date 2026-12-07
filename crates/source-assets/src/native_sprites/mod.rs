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

mod noise;
mod particles;
mod snapshot;

use std::collections::HashSet;

pub use noise::{
    NativeNoiseTexture2d, NativeNoiseVolume3d, generate_procedural_blue_noise_2d,
    generate_procedural_smoke_noise_3d,
};
pub use particles::{
    DistanceAlpha, ParticleCurve, ParticleProfile, ParticleProfiles, ParticleRange, ParticleVector,
};
pub use snapshot::NativeFireTemplate;

use crate::{
    Cs2AssetStore, Encoding, NativeMip, NativeTexture, Resource, Result, SourceAssetError,
    VpkArchive, VtexEncoding, VtexMip, decode_vtex_mip_chain, decode_vtex_to_browser_image,
    vtex::{
        decode_vtex_atlas_chain, read_rgba_volume, read_vtex_archive_level,
        read_vtex_archive_rgba_level, read_vtex_archive_sprite, read_vtex_level,
    },
};

const FIRE_TEXTURE: &str = "materials/particle/fire_small_sim/fire_small_sim_b.vtex_c";
const MOLOTOV_CENTER_TEXTURE: &str = "materials/particle/fire_small_sim/fire_small_sim_a.vtex_c";
const MOLOTOV_OUTLINE_TEXTURE: &str =
    "materials/particle/fire_small_sim/fire_small_sim_b_desat.vtex_c";
const INCENDIARY_OUTLINE_TEXTURE: &str =
    "materials/particle/fire_small_sim/fire_small_sim_a_v02.vtex_c";
const INCENDIARY_GAS_TEXTURE: &str = "materials/particle/fire_gas/fire_gas_batch_a_v2.vtex_c";
const CT_IGNITION_BURST: &str = "materials/particle/fire_gas/fire_gas_batch_b_top_v2.vtex_c";
const HE_FLARE_TEXTURE: &str = "materials/particle/particle_flares/particle_flare_001.vtex_c";
const HE_LENS_TEXTURE: &str = "materials/particle/particle_anamorphic_lens.vtex_c";
const HE_FIREBALL_SMOKE: &str =
    "materials/particle/explosion_fireballs/smoke/explosion_fireball_01_smoke.vtex_c";
const HE_FIREBALL_HEAT: &str =
    "materials/particle/explosion_fireballs/heat/explosion_fireball_01_heat.vtex_c";
const HE_FIREBALL_FLAME: &str =
    "materials/particle/explosion_fireballs/flame/explosion_fireball_01_flame.vtex_c";

const SMOKE_NOISE: &str = "materials/dev/noise/worley_perlin_z0000_tga_37c9ebc1.vtex_c";
const SMOKE_NOISE_EDGE: u16 = 128;
const SMOKE_DITHER: &str = "textures/dev/blue_noise_256.vtex_c";
const SMOKE_DITHER_EDGE: u16 = 256;
const PROCEDURAL_BLUE_NOISE_EDGE: u32 = 64;
const FLASH_SPRITE: &str = "materials/particle/particle_flares/aircraft_blue.vtex_c";
const FLASH_SPRITE_EDGE: u32 = 256;

const SCOPE_CIRCLE: &str = "panorama/images/hud/scope/scope_circle_png.vtex_c";
const SCOPE_LENS: &str = "panorama/images/hud/scope/scope_lens_tga.vtex_c";
const SCOPE_LINE_BLUR: &str = "panorama/images/hud/scope/scope_line_blur_tga.vtex_c";
const TRACER_TEXTURE: &str = "materials/effects/spark.vtex_c";
const MOLOTOV_SCORCH: &str = "materials/decaltests/molotovscorch_tga_1dd246a4.vtex_c";
const HE_SCORCH: &str = "materials/decals/scorch1_color_tga_46cbff9b.vtex_c";
const BLOOD_DECAL_ALBEDO: &str =
    "materials/decals/blood/blood_decals_10_color.0_tga_f846d93.vtex_c";
const BLOOD_DECAL_NORMAL: &str =
    "materials/decals/blood/blood_decals_10_normal_blr.0_tga_ca3f9afa.vtex_c";
const BLOOD_TILE: u32 = 512;
const CONCRETE_DECAL: &str = "materials/decals/concrete/shot1_color_tga_84e76f0f.vtex_c";
const WOOD_DECAL: &str = "materials/decals/wood/shot1_color_tga_cca04ada.vtex_c";
const METAL_DECAL: &str = "materials/decals/metal/bullethole_metal_1_color_psd_dd6383dc.vtex_c";
const C4_LED: &str = "materials/effects/yellowflare.vtex_c";
const C4_COOKIE: &str = "materials/effects/c4_bomb_led_cookie.vtex_c";

const MUZZLE_FIRE: &str = "materials/particle/fire_gas/fire_gas_batch_b_top.vtex_c";
const MUZZLE_FLAME: &str = "materials/particle/flames/flame_omni.vtex_c";
const MUZZLE_ALTERNATE: &str = "materials/particle/simulated/steam/wispy_steam_burst_b.vtex_c";
const MUZZLE_SMOKE: &str = "materials/particle/smoke/smokeburst/smokeloop_i_0_sc_hardedge.vtex_c";
const IMPACT_SPARK: &str = "materials/particle/sparks/sparks.vtex_c";
const IMPACT_DUST: &str = "materials/particle/smoke/smokeburst/smokeloop_i_0_sc.vtex_c";
const BLOOD_SPRAY: &str = "materials/particle/fluids/blood/blood_spray_multi.vtex_c";
const HEADSHOT_SHEET: &str = "materials/particle/headshot/headshot.vtex_c";

const FIRE_EDGE_SNAP: &str = "particles/inferno_fx/fire_edge.vsnap_c";
const FIRE_FILLER_SNAP: &str = "particles/inferno_fx/fire_filler.vsnap_c";

const FLARE_EDGE: u32 = 512;
const SQUARE_ATLAS_EDGE: u32 = 1024;
const ATLAS_EDGE: u32 = 2048;
const MAX_SEQUENCES: usize = 64;
const MAX_SEQUENCE_FRAMES: usize = 1024;
const MAX_FRAMES: usize = 4096;

/// One timed frame inside a [`NativeSpriteSequence`].
#[derive(Debug, Clone, PartialEq)]
pub struct NativeSpriteFrame {
    /// Relative display time of this frame within its sequence.
    pub duration: f32,
    /// Normalized `[u_min, v_min, u_max, v_max]` of the cropped pixel region (V grows down).
    pub cropped: [f32; 4],
    /// Normalized `[u_min, v_min, u_max, v_max]` of the unclipped frame rectangle.
    pub uncropped: [f32; 4],
}

/// One authored animation sequence inside a [`NativeSpriteSheet`].
#[derive(Debug, Clone, PartialEq)]
pub struct NativeSpriteSequence {
    pub id: u32,
    pub clamp: bool,
    pub total_time: f32,
    pub frames: Vec<NativeSpriteFrame>,
}

/// Animated CS2 particle sprite sheet with its GPU-ready texture and compiled `SHEET` sequences.
#[derive(Debug, Clone)]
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

/// Complete in-memory CS2 utility, combat, decal, HUD, noise, and particle-profile pack
/// for `vibe-cs-renderer`.
#[derive(Debug, Clone)]
pub struct NativeUtilitySprites {
    // Inferno / Molotov / Incendiary animated sprite sheets.
    pub fire: NativeSpriteSheet,
    pub molotov_outline: NativeSpriteSheet,
    pub incendiary_outline: NativeSpriteSheet,
    pub molotov_center: NativeSpriteSheet,
    pub incendiary_gas: NativeSpriteSheet,
    pub ct_ignition_burst: NativeSpriteSheet,

    // HE Grenade & Flashbang textures and fireball sprite sheets.
    pub he_flare: NativeTexture,
    pub he_lens: NativeTexture,
    pub he_fireball_smoke: NativeSpriteSheet,
    pub he_fireball_heat: NativeSpriteSheet,
    pub he_fireball_flame: NativeSpriteSheet,
    pub flash_sprite: Option<NativeTexture>,

    // Combat & weapon animated sprite sheets.
    pub muzzle_fire: NativeSpriteSheet,
    pub muzzle_flame: NativeSpriteSheet,
    pub muzzle_alternate: NativeSpriteSheet,
    pub muzzle_smoke: NativeSpriteSheet,
    pub impact_spark: NativeSpriteSheet,
    pub impact_dust: NativeSpriteSheet,
    pub blood_spray: NativeSpriteSheet,
    pub headshot: NativeSpriteSheet,

    // World decals, tracers, C4 glow, and sniper scope HUD textures.
    pub scope_circle: NativeTexture,
    pub scope_lens: NativeTexture,
    pub scope_line_blur: NativeTexture,
    pub tracer: NativeTexture,
    pub molotov_scorch: NativeTexture,
    pub he_scorch: NativeTexture,
    pub blood_decal_albedo: NativeTexture,
    pub blood_decal_normal: NativeTexture,
    pub concrete_decal: NativeTexture,
    pub wood_decal: NativeTexture,
    pub metal_decal: NativeTexture,
    pub c4_led: NativeTexture,
    pub c4_cookie: NativeTexture,

    // Volumetric 3D Worley-Perlin smoke noise (RG8) & 2D blue-noise dither (R8).
    pub smoke_noise_3d: NativeNoiseVolume3d,
    pub blue_noise: NativeNoiseTexture2d,

    // Inferno SNAP fire particle site layouts.
    pub fire_edge: NativeFireTemplate,
    pub fire_filler: NativeFireTemplate,

    // Authored .vpcf_c KV3 particle profiles.
    pub particles: ParticleProfiles,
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

        let fire = read_sheet(&package, FIRE_TEXTURE, ATLAS_EDGE, 1)?;
        let molotov_outline = read_sheet(&package, MOLOTOV_OUTLINE_TEXTURE, ATLAS_EDGE, 1)?;
        let incendiary_outline =
            read_sheet(&package, INCENDIARY_OUTLINE_TEXTURE, SQUARE_ATLAS_EDGE, 1)?;
        let molotov_center = read_sheet(&package, MOLOTOV_CENTER_TEXTURE, SQUARE_ATLAS_EDGE, 1)?;
        let incendiary_gas = read_sheet(&package, INCENDIARY_GAS_TEXTURE, ATLAS_EDGE, 1)?;
        let ct_ignition_burst = read_sheet(&package, CT_IGNITION_BURST, SQUARE_ATLAS_EDGE, 1)?;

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

        let flash_sprite = read_flash_sprite(core.as_ref())?;

        let muzzle_fire = read_sheet(&package, MUZZLE_FIRE, ATLAS_EDGE, 1)?;
        let muzzle_flame = read_sheet(&package, MUZZLE_FLAME, SQUARE_ATLAS_EDGE, 1)?;
        let muzzle_alternate = read_sheet(&package, MUZZLE_ALTERNATE, SQUARE_ATLAS_EDGE, 1)?;
        let muzzle_smoke = read_sheet(&package, MUZZLE_SMOKE, SQUARE_ATLAS_EDGE, 2)?;
        let impact_spark = read_sheet(&package, IMPACT_SPARK, 256, 1)?;
        let impact_dust = read_sheet(&package, IMPACT_DUST, SQUARE_ATLAS_EDGE, 2)?;
        let blood_spray = read_sheet(&package, BLOOD_SPRAY, ATLAS_EDGE, 2)?;
        let headshot = read_sheet(&package, HEADSHOT_SHEET, SQUARE_ATLAS_EDGE, 4)?;

        let scope_circle = read_png_texture(&package, SCOPE_CIRCLE)?;
        let scope_lens = read_rgba_texture(&package, SCOPE_LENS)?;
        let scope_line_blur = read_rgba_texture(&package, SCOPE_LINE_BLUR)?;
        let tracer = read_rgba_texture(&package, TRACER_TEXTURE)?;
        let molotov_scorch = read_bc7_texture(&package, MOLOTOV_SCORCH, u32::MAX)?;
        let he_scorch = read_bc7_texture(&package, HE_SCORCH, u32::MAX)?;
        let blood_decal_albedo = read_blood_tile(&package, BLOOD_DECAL_ALBEDO)?;
        let blood_decal_normal = read_blood_tile(&package, BLOOD_DECAL_NORMAL)?;
        let concrete_decal = read_bc7_texture(&package, CONCRETE_DECAL, u32::MAX)?;
        let wood_decal = read_bc7_texture(&package, WOOD_DECAL, u32::MAX)?;
        let metal_decal = read_bc7_texture(&package, METAL_DECAL, u32::MAX)?;
        let c4_led = read_rgba_texture(&package, C4_LED)?;
        let c4_cookie = read_rgba_texture(&package, C4_COOKIE)?;

        let smoke_noise_3d = read_smoke_noise(&package.read(SMOKE_NOISE)?)?;
        let blue_noise = match read_smoke_dither(core.as_ref())? {
            Some(dither) => dither,
            None => generate_procedural_blue_noise_2d(PROCEDURAL_BLUE_NOISE_EDGE),
        };

        let fire_edge = snapshot::read_fire_template(&package.read(FIRE_EDGE_SNAP)?, false)?;
        let fire_filler = snapshot::read_fire_template(&package.read(FIRE_FILLER_SNAP)?, true)?;

        let particles = ParticleProfiles::read(&package)?;

        Ok(NativeUtilitySprites {
            fire,
            molotov_outline,
            incendiary_outline,
            molotov_center,
            incendiary_gas,
            ct_ignition_burst,
            he_flare,
            he_lens,
            he_fireball_smoke,
            he_fireball_heat,
            he_fireball_flame,
            flash_sprite,
            muzzle_fire,
            muzzle_flame,
            muzzle_alternate,
            muzzle_smoke,
            impact_spark,
            impact_dust,
            blood_spray,
            headshot,
            scope_circle,
            scope_lens,
            scope_line_blur,
            tracer,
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
            blue_noise,
            fire_edge,
            fire_filler,
            particles,
        })
    }
}

fn read_smoke_noise(bytes: &[u8]) -> Result<NativeNoiseVolume3d> {
    let resource = Resource::parse(bytes)?;
    let data = resource.required(*b"DATA")?.data;
    let payload = &bytes[resource.declared_size()..];
    let edge = SMOKE_NOISE_EDGE.to_le_bytes();
    // The shipped noise has one raw RGBA8888 mip. Pack the GPU's two channels
    // directly instead of allocating and decoding a general-purpose color volume.
    let raw_rgba = data.get(..40).is_some_and(|header| {
        header[..2] == [1, 0]
            && u16::from_le_bytes([header[2], header[3]]) & 0x70 == 0x20
            && header[20..26].as_chunks::<2>().0 == [edge; 3]
            && header[26..28] == [4, 1]
            && payload.len() == 4 * usize::from(SMOKE_NOISE_EDGE).pow(3)
    });
    let decoded;
    let rgba = if raw_rgba {
        payload
    } else {
        decoded = read_rgba_volume(bytes, SMOKE_NOISE_EDGE)?;
        &decoded
    };
    let mut packed = Vec::with_capacity(2 * usize::from(SMOKE_NOISE_EDGE).pow(3));
    packed.extend(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .flat_map(|texel| [texel[0], texel[1]]),
    );
    let edge_u32 = u32::from(SMOKE_NOISE_EDGE);
    Ok(NativeNoiseVolume3d {
        dims: [edge_u32, edge_u32, edge_u32],
        data: packed,
    })
}

/// The smoke pixel shader reads only the red channel of this linear 2D texture.
fn read_smoke_dither(core: Option<&VpkArchive>) -> Result<Option<NativeNoiseTexture2d>> {
    let Some(core) = core else {
        return Ok(None);
    };
    let bytes = match core.read(SMOKE_DITHER) {
        Ok(bytes) => bytes,
        Err(SourceAssetError::EntryNotFound(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mip = read_vtex_level(&bytes, u32::MAX)?;
    let edge = u32::from(SMOKE_DITHER_EDGE);
    if (mip.format, mip.width, mip.height) != (4, edge, edge) {
        return Err(invalid_texture(
            "expected a 256 by 256 RGBA8888 smoke dither texture",
        ));
    }
    let data = mip
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[0])
        .collect();
    Ok(Some(NativeNoiseTexture2d {
        dims: [edge, edge],
        data,
    }))
}

fn read_flash_sprite(core: Option<&VpkArchive>) -> Result<Option<NativeTexture>> {
    let Some(core) = core else {
        return Ok(None);
    };
    let mip = match read_vtex_archive_level(core, FLASH_SPRITE, FLASH_SPRITE_EDGE) {
        Ok(mip) => mip,
        Err(SourceAssetError::EntryNotFound(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    if mip.format != 1 || mip.width != mip.height {
        return Err(invalid_texture("expected a square BC1 flash sprite"));
    }
    Ok(Some(NativeTexture {
        encoding: Encoding::Bc1,
        mips: vec![NativeMip {
            width: mip.width,
            height: mip.height,
            data: mip.data,
        }],
    }))
}

fn read_sheet(
    package: &VpkArchive,
    path: &str,
    max_edge: u32,
    images_per_frame: u32,
) -> Result<NativeSpriteSheet> {
    let (sheet, mip) = read_vtex_archive_sprite(package, path, max_edge)?;
    let encoding = match mip.format {
        2 => Encoding::Bc3,
        4 => Encoding::Rgba8,
        19 => Encoding::Bc6h,
        other => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(other)),
    };
    let sequences = read_sequences(&sheet, images_per_frame)?;
    Ok(NativeSpriteSheet {
        texture: NativeTexture {
            encoding,
            mips: vec![NativeMip {
                width: mip.width,
                height: mip.height,
                data: mip.data,
            }],
        },
        sequences,
    })
}

fn read_rgba_texture(package: &VpkArchive, path: &str) -> Result<NativeTexture> {
    let level = read_vtex_archive_rgba_level(package, path, u32::MAX)?;
    Ok(NativeTexture {
        encoding: Encoding::Rgba8,
        mips: vec![NativeMip {
            width: level.width,
            height: level.height,
            data: level.data,
        }],
    })
}

fn read_bc7_texture(package: &VpkArchive, path: &str, min_edge: u32) -> Result<NativeTexture> {
    let level = read_vtex_archive_level(package, path, min_edge)?;
    if level.format != 20 {
        return Err(invalid_texture(format!("expected BC7 in {path}")));
    }
    Ok(NativeTexture {
        encoding: Encoding::Bc7,
        mips: vec![NativeMip {
            width: level.width,
            height: level.height,
            data: level.data,
        }],
    })
}

fn read_blood_tile(package: &VpkArchive, path: &str) -> Result<NativeTexture> {
    let texture = read_bc7_texture(package, path, BLOOD_TILE)?;
    let mip = &texture.mips[0];
    if (mip.width, mip.height) != (BLOOD_TILE, BLOOD_TILE) {
        return Err(invalid_texture(format!(
            "expected a 512-square BC7 mip in {path}"
        )));
    }
    Ok(texture)
}

fn read_png_texture(package: &VpkArchive, path: &str) -> Result<NativeTexture> {
    let image = decode_vtex_to_browser_image(&package.read(path)?)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(image.bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|error| invalid_texture(error.to_string()))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| invalid_texture("scope PNG size"))?;
    let mut data = vec![0; size];
    let frame = reader
        .next_frame(&mut data)
        .map_err(|error| invalid_texture(error.to_string()))?;
    let data = match frame.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|[r, g, b]| [*r, *g, *b, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|[v, a]| [*v, *v, *v, *a])
            .collect(),
        png::ColorType::Grayscale => data.into_iter().flat_map(|v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => return Err(invalid_texture("unexpanded scope PNG palette")),
    };
    Ok(NativeTexture {
        encoding: Encoding::Rgba8,
        mips: vec![NativeMip {
            width: frame.width,
            height: frame.height,
            data,
        }],
    })
}

fn texture_from_vtex_mips(
    encoding: Encoding,
    levels: impl IntoIterator<Item = VtexMip>,
) -> NativeTexture {
    NativeTexture {
        encoding,
        mips: levels
            .into_iter()
            .map(|level| NativeMip {
                width: level.width,
                height: level.height,
                data: level.data,
            })
            .collect(),
    }
}

fn invalid_texture(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidCompiledTexture {
        offset: 0,
        message: message.into(),
    }
}

fn positive(n: f32) -> bool {
    n.is_finite() && n > 0.0
}

/// Parses and validates a compiled Source 2 `SHEET` extra-data block.
///
/// All offsets are relative to their own field, including the three nested tables.
fn read_sequences(sheet: &[u8], images_per_frame: u32) -> Result<Vec<NativeSpriteSequence>> {
    let word = |at: usize| -> Result<u32> {
        let bytes = sheet
            .get(at..)
            .and_then(|b| b.first_chunk())
            .ok_or_else(|| invalid_texture("truncated sprite sheet"))?;
        Ok(u32::from_le_bytes(*bytes))
    };
    let number = |at| word(at).map(f32::from_bits);
    let offset = |field| -> Result<usize> {
        let relative = word(field)?.cast_signed();
        field
            .checked_add_signed(relative as isize)
            .filter(|at| *at < sheet.len())
            .ok_or_else(|| invalid_texture("sprite offset outside sheet"))
    };
    let table = |base: usize, count: usize, stride: usize| -> Result<_> {
        let end = base
            .checked_add(count * stride)
            .filter(|end| *end <= sheet.len())
            .ok_or_else(|| invalid_texture("sprite table outside sheet"))?;
        Ok((base..end).step_by(stride))
    };
    let count = word(4)? as usize;
    if !(1..=MAX_SEQUENCES).contains(&count) {
        return Err(invalid_texture("invalid sequence count"));
    }
    let mut sequences = Vec::with_capacity(count);
    let mut ids = HashSet::with_capacity(count);
    let mut total_frames = 0;
    for seq in table(offset(0)?, count, 32)? {
        let id = word(seq)?;
        let [clamp, _alpha_crop, no_color, no_alpha] = word(seq + 4)?.to_le_bytes();
        if clamp > 1 || no_color != 0 || no_alpha != 0 {
            return Err(invalid_texture("unsupported sprite sequence flags"));
        }
        let frame_count = word(seq + 12)? as usize;
        if !(1..=MAX_SEQUENCE_FRAMES).contains(&frame_count)
            || total_frames + frame_count > MAX_FRAMES
        {
            return Err(invalid_texture("invalid sprite frame count"));
        }
        total_frames += frame_count;
        let total_time = number(seq + 16)?;
        if !ids.insert(id) || !positive(total_time) {
            return Err(invalid_texture("invalid sprite sequence"));
        }
        let mut frames = Vec::with_capacity(frame_count);
        for frame in table(offset(seq + 8)?, frame_count, 12)? {
            if word(frame + 8)? != images_per_frame {
                return Err(invalid_texture(
                    "unexpected number of images in sprite frame",
                ));
            }
            let image = offset(frame + 4)?;
            // Later images are auxiliary texture inputs such as flow or normals.
            let _ = table(image, images_per_frame as usize, 32)?;
            let uv = |start| -> Result<[f32; 4]> {
                Ok([
                    number(start)?,
                    number(start + 4)?,
                    number(start + 8)?,
                    number(start + 12)?,
                ])
            };
            let parsed = NativeSpriteFrame {
                duration: number(frame)?,
                cropped: uv(image)?,
                uncropped: uv(image + 16)?,
            };
            validate_frame(&parsed)?;
            frames.push(parsed);
        }
        if !frames.iter().any(|frame| positive(frame.duration)) {
            return Err(invalid_texture("sprite sequence has no timed frames"));
        }
        sequences.push(NativeSpriteSequence {
            id,
            clamp: clamp != 0,
            total_time,
            frames,
        });
    }
    Ok(sequences)
}

fn validate_frame(frame: &NativeSpriteFrame) -> Result<()> {
    let [x, y, right, bottom] = frame.cropped;
    let [u, v, max_u, max_v] = frame.uncropped;
    // A point crop is a timed, fully transparent sprite frame.
    #[expect(
        clippy::float_cmp,
        reason = "coincident UV corners encode an empty frame"
    )]
    let empty = x == right && y == bottom;
    if !(frame.duration.is_finite()
        && frame.duration >= 0.0
        && frame.cropped.iter().all(|n| (0.0..=1.0).contains(n))
        && frame.uncropped.iter().all(|n| n.is_finite())
        && ((x < right && y < bottom) || empty)
        && u < max_u
        && v < max_v
        && u <= x
        && v <= y
        && max_u >= right
        && max_v >= bottom)
    {
        return Err(invalid_texture("invalid sprite frame"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet_bytes() -> Vec<u8> {
        // A sequence header, a frame header and its one image. Offsets are field-relative.
        [
            8,
            1,
            7,
            1,
            24,
            1,
            1.0_f32.to_bits(),
            0,
            0,
            0,
            1.0_f32.to_bits(),
            8,
            1,
        ]
        .into_iter()
        .chain([0.25_f32, 0.25, 0.5, 0.75, 0.0, 0.0, 1.0, 1.0].map(f32::to_bits))
        .flat_map(u32::to_le_bytes)
        .collect()
    }

    #[test]
    fn reads_duration_and_trimmed_rectangles_relative_to_the_full_frame() {
        let sequences = read_sequences(&sheet_bytes(), 1).unwrap();
        assert_eq!(sequences[0].id, 7);
        assert!(sequences[0].clamp);
        let frame = &sequences[0].frames[0];
        assert_eq!(frame.duration, 1.0);
        assert_eq!(frame.cropped, [0.25, 0.25, 0.5, 0.75]);
        assert_eq!(frame.uncropped, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn accepts_point_crop_empty_frame_and_rejects_inverted_rectangles() {
        let mut empty = sheet_bytes();
        let point = [0.5_f32, 0.5, 0.5, 0.5];
        for (i, val) in point.into_iter().enumerate() {
            let at = 52 + i * 4;
            empty[at..at + 4].copy_from_slice(&val.to_le_bytes());
        }
        assert!(read_sequences(&empty, 1).is_ok());

        let mut bad_uncropped = sheet_bytes();
        bad_uncropped[76..80].copy_from_slice(&0.4_f32.to_le_bytes());
        assert!(read_sequences(&bad_uncropped, 1).is_err());
    }

    #[test]
    fn refuses_truncated_or_oversized_sheet_tables() {
        let valid = sheet_bytes();
        for n in 0..valid.len() {
            assert!(read_sequences(&valid[..n], 1).is_err());
        }
        for (at, value) in [
            (0, i32::MIN.cast_unsigned()),
            (4, 65),
            (20, 1025),
            (44, i32::MAX.cast_unsigned()),
            (48, 2),
        ] {
            let mut bad = valid.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(read_sequences(&bad, 1).is_err());
        }
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn loads_installed_native_utility_sprites() {
        let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
        let sprites = store.load_native_utility_sprites().unwrap();

        assert_eq!(sprites.fire.width(), 2048);
        assert_eq!(sprites.fire.height(), 1024);
        assert_eq!(sprites.fire.texture.encoding, Encoding::Bc3);
        assert_eq!(
            sprites
                .fire
                .sequences
                .iter()
                .map(|s| s.frames.len())
                .collect::<Vec<_>>(),
            [32, 33, 33, 33]
        );
        assert_eq!(sprites.molotov_outline.width(), 2048);
        assert_eq!(sprites.molotov_outline.sequences.len(), 4);
        assert_eq!(sprites.incendiary_outline.width(), 1024);
        assert_eq!(sprites.incendiary_outline.texture.encoding, Encoding::Bc6h);
        assert_eq!(sprites.incendiary_outline.sequences.len(), 7);
        assert_eq!(
            (
                sprites.molotov_center.width(),
                sprites.molotov_center.height()
            ),
            (1024, 1024)
        );
        assert_eq!(sprites.incendiary_gas.width(), 2048);
        assert!((0..8).all(|id| sprites.incendiary_gas.sequence(id).is_some()));
        assert_eq!(
            (
                sprites.ct_ignition_burst.width(),
                sprites.ct_ignition_burst.height()
            ),
            (1024, 1024)
        );
        assert!((0..8).all(|id| sprites.ct_ignition_burst.sequence(id).is_some()));

        assert_eq!(sprites.he_flare.encoding, Encoding::Bc3);
        assert_eq!(
            (sprites.he_flare.mips[0].width, sprites.he_flare.mips[0].height),
            (512, 512)
        );
        assert_eq!(sprites.he_lens.encoding, Encoding::Bc3);
        assert_eq!(
            (sprites.he_lens.mips[0].width, sprites.he_lens.mips[0].height),
            (256, 256)
        );
        for (sheet, width, height, frames) in [
            (&sprites.he_fireball_smoke, 1024, 1024, 32),
            (&sprites.he_fireball_heat, 512, 256, 16),
            (&sprites.he_fireball_flame, 512, 256, 16),
        ] {
            assert_eq!(sheet.texture.encoding, Encoding::Rgba8);
            assert_eq!((sheet.width(), sheet.height()), (width, height));
            assert_eq!(sheet.sequences.len(), 5);
            assert!(sheet.sequences.iter().all(|s| s.frames.len() == frames));
        }

        assert_eq!(sprites.smoke_noise_3d.dims, [128, 128, 128]);
        assert_eq!(sprites.smoke_noise_3d.data.len(), 2 * 128 * 128 * 128);
        if store.engine_package_path().unwrap().is_some() {
            assert_eq!(sprites.blue_noise.dims, [256, 256]);
            assert_eq!(sprites.blue_noise.data.len(), 256 * 256);
            assert!(sprites.flash_sprite.is_some());
        } else {
            assert_eq!(
                sprites.blue_noise.dims,
                [PROCEDURAL_BLUE_NOISE_EDGE, PROCEDURAL_BLUE_NOISE_EDGE]
            );
        }

        assert_eq!(sprites.blood_decal_albedo.encoding, Encoding::Bc7);
        assert_eq!(
            (
                sprites.blood_decal_albedo.mips[0].width,
                sprites.blood_decal_albedo.mips[0].height
            ),
            (512, 512)
        );
        assert_eq!(sprites.blood_decal_normal.encoding, Encoding::Bc7);
        assert_eq!(
            (
                sprites.blood_decal_normal.mips[0].width,
                sprites.blood_decal_normal.mips[0].height
            ),
            (512, 512)
        );

        assert_eq!(sprites.fire_edge.count(), 177);
        assert!(sprites.fire_edge.opacity.is_none());
        assert_eq!(sprites.fire_filler.count(), 285);
        assert_eq!(sprites.fire_filler.opacity.as_ref().unwrap().len(), 285);
        assert_eq!(sprites.fire_filler.scratch.as_ref().unwrap().len(), 285);

        assert_eq!(sprites.particles.len(), particles::PARTICLE_GRAPHS.len());
        assert!(sprites.particles.get("heLens").unwrap().distance_alpha.is_some());
    }
}
