//! Native particles, decals, HUD textures, and smoke noise. The compiled SHEET layout
//! follows Source 2 Viewer v21.1, Texture.GetSpriteSheetData (see ../licenses/ValveResourceFormat-MIT.txt).
//! Frame durations are relative display times. UVs are normalized, with V growing down.
//! The unclipped rectangle positions the frame on its particle. Only its cropped region has image data.

mod native;
mod snapshot;

use std::collections::HashSet;

use native::{NativeSprites, ParticleProfiles};
use snapshot::Snapshot;

use serde::{Deserialize, Serialize};

use crate::{
    Cs2AssetStore, Result, SourceAssetError, VpkArchive, VtexEncoding, VtexMip,
    container::{Encoding, Format, Mip, Texture},
    decode_vtex_mip_chain,
    resource::Resource,
    vtex::read_vtex_archive_sprite,
};

pub const UTILITY_SPRITES_REVISION: u32 = 11;
pub const UTILITY_SPRITES_MAX_BYTES: usize = 32 * 1024 * 1024;
const FORMAT: Format = Format {
    magic: *b"VSPR",
    version: 7,
    limit: UTILITY_SPRITES_MAX_BYTES,
    label: "utility sprites",
    bytes_label: "utility sprite bytes",
};
const FIRE_TEXTURE: &str = "materials/particle/fire_small_sim/fire_small_sim_b.vtex_c";
const MOLOTOV_CENTER_TEXTURE: &str = "materials/particle/fire_small_sim/fire_small_sim_a.vtex_c";
const MOLOTOV_OUTLINE_TEXTURE: &str =
    "materials/particle/fire_small_sim/fire_small_sim_b_desat.vtex_c";
const INCENDIARY_OUTLINE_TEXTURE: &str =
    "materials/particle/fire_small_sim/fire_small_sim_a_v02.vtex_c";
const INCENDIARY_GAS_TEXTURE: &str = "materials/particle/fire_gas/fire_gas_batch_a_v2.vtex_c";
const CT_IGNITION_BURST: &str = "materials/particle/fire_gas/fire_gas_batch_b_top_v2.vtex_c";
const HE_LENS: &str = "materials/particle/particle_anamorphic_lens.vtex_c";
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
const FLASH_SPRITE: &str = "materials/particle/particle_flares/aircraft_blue.vtex_c";
const FLASH_SPRITE_EDGE: u32 = 256;
const SQUARE_ATLAS_EDGE: u32 = 1024;
const HE_FLARE_TEXTURE: &str = "materials/particle/particle_flares/particle_flare_001.vtex_c";
const FLARE_EDGE: u32 = 512;
const ATLAS_EDGE: u32 = 2048;
const MAX_SEQUENCES: usize = 64;
const MAX_SEQUENCE_FRAMES: usize = 1024;
const MAX_FRAMES: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(flatten)]
    fire: SpriteSheet,
    he_flare: Texture,
    molotov_outline: SpriteSheet,
    incendiary_outline: SpriteSheet,
    molotov_center: SpriteSheet,
    fire_edge: Snapshot,
    fire_filler: Snapshot,
    smoke_noise: NoiseImage,
    incendiary_gas: SpriteSheet,
    ct_ignition_burst: SpriteSheet,
    he_lens: Texture,
    he_fireball_smoke: SpriteSheet,
    he_fireball_heat: SpriteSheet,
    he_fireball_flame: SpriteSheet,
    #[serde(deserialize_with = "Option::deserialize")]
    smoke_dither: Option<NoiseImage>,
    #[serde(deserialize_with = "Option::deserialize")]
    flash_sprite: Option<Texture>,
    native: NativeSprites,
    #[serde(default, skip_serializing_if = "ParticleProfiles::is_empty")]
    particles: ParticleProfiles,
}

#[derive(Serialize, Deserialize)]
struct NoiseImage {
    edge: u16,
    offset: usize,
}

#[derive(Serialize, Deserialize)]
struct SpriteSheet {
    texture: Texture,
    sequences: Vec<Sequence>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sequence {
    id: u32,
    clamp: bool,
    total_time: f32,
    frames: Vec<Frame>,
}

#[derive(Serialize, Deserialize)]
struct Frame {
    duration: f32,
    cropped: [f32; 4],
    uncropped: [f32; 4],
}

/// Build the utility sprite container from the locally installed package.
pub fn build_utility_sprites(store: &Cs2AssetStore) -> Result<Vec<u8>> {
    let package = store
        .package()
        .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".into()))?;
    let mut pixels = Vec::new();
    let fire = read_sheet(&package, FIRE_TEXTURE, ATLAS_EDGE, &mut pixels)?;
    let flare = decode_vtex_mip_chain(&package.read(HE_FLARE_TEXTURE)?, FLARE_EDGE)?;
    if flare.encoding != VtexEncoding::Bc3 {
        return Err(FORMAT.invalid("expected a BC3 flare texture"));
    }
    let he_flare = append_sprite(&mut pixels, Encoding::Bc3, flare.mips);
    let molotov_outline = read_sheet(&package, MOLOTOV_OUTLINE_TEXTURE, ATLAS_EDGE, &mut pixels)?;
    let incendiary_outline = read_sheet(
        &package,
        INCENDIARY_OUTLINE_TEXTURE,
        SQUARE_ATLAS_EDGE,
        &mut pixels,
    )?;
    let molotov_center = read_sheet(
        &package,
        MOLOTOV_CENTER_TEXTURE,
        SQUARE_ATLAS_EDGE,
        &mut pixels,
    )?;
    let fire_edge = Snapshot::read(
        &package.read("particles/inferno_fx/fire_edge.vsnap_c")?,
        &mut pixels,
        false,
    )?;
    let fire_filler = Snapshot::read(
        &package.read("particles/inferno_fx/fire_filler.vsnap_c")?,
        &mut pixels,
        true,
    )?;
    let smoke_noise = read_smoke_noise(&package.read(SMOKE_NOISE)?, &mut pixels)?;
    let incendiary_gas = read_sheet(&package, INCENDIARY_GAS_TEXTURE, ATLAS_EDGE, &mut pixels)?;
    let ct_ignition_burst =
        read_sheet(&package, CT_IGNITION_BURST, SQUARE_ATLAS_EDGE, &mut pixels)?;
    let lens = crate::vtex::decode_vtex_atlas_chain(&package.read(HE_LENS)?, FLARE_EDGE)?;
    let he_lens = append_sprite(
        &mut pixels,
        Encoding::of_vtex(lens.encoding),
        lens.mips.into_iter().take(1),
    );
    let he_fireball_smoke =
        read_sheet(&package, HE_FIREBALL_SMOKE, SQUARE_ATLAS_EDGE, &mut pixels)?;
    let he_fireball_heat = read_sheet(&package, HE_FIREBALL_HEAT, FLARE_EDGE, &mut pixels)?;
    let he_fireball_flame = read_sheet(&package, HE_FIREBALL_FLAME, FLARE_EDGE, &mut pixels)?;
    let core = store.engine_package()?;
    let smoke_dither = read_smoke_dither(core.as_ref(), &mut pixels)?;
    let flash_sprite = if let Some(core) = core.as_ref() {
        let mip = crate::vtex::read_vtex_archive_level(core, FLASH_SPRITE, FLASH_SPRITE_EDGE)?;
        if mip.format != 1 || mip.width != mip.height {
            return Err(FORMAT.invalid("expected a square BC1 flash sprite"));
        }
        Some(append_sprite(
            &mut pixels,
            Encoding::Bc1,
            [VtexMip {
                width: mip.width,
                height: mip.height,
                data: mip.data,
            }],
        ))
    } else {
        None
    };
    let native = NativeSprites::read(&package, &mut pixels)?;
    let particles = ParticleProfiles::read(&package)?;
    let manifest = Manifest {
        fire,
        he_flare,
        molotov_outline,
        incendiary_outline,
        molotov_center,
        fire_edge,
        fire_filler,
        smoke_noise,
        incendiary_gas,
        ct_ignition_burst,
        he_lens,
        he_fireball_smoke,
        he_fireball_heat,
        he_fireball_flame,
        smoke_dither,
        flash_sprite,
        native,
        particles,
    };
    manifest.check(&pixels)?;
    FORMAT.seal(&manifest, pixels, FORMAT.limit)
}

fn read_smoke_noise(bytes: &[u8], pixels: &mut Vec<u8>) -> Result<NoiseImage> {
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
        decoded = crate::vtex::read_rgba_volume(bytes, SMOKE_NOISE_EDGE)?;
        &decoded
    };
    let noise = NoiseImage {
        edge: SMOKE_NOISE_EDGE,
        offset: pixels.len(),
    };
    pixels.extend(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .flat_map(|texel| [texel[0], texel[1]]),
    );
    Ok(noise)
}

/// The smoke pixel shader reads only the red channel of this linear 2D texture.
fn read_smoke_dither(
    core: Option<&VpkArchive>,
    pixels: &mut Vec<u8>,
) -> Result<Option<NoiseImage>> {
    let Some(core) = core else {
        return Ok(None);
    };
    let bytes = match core.read(SMOKE_DITHER) {
        Ok(bytes) => bytes,
        Err(SourceAssetError::EntryNotFound(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mip = crate::vtex::read_vtex_level(&bytes, u32::MAX)?;
    let edge = u32::from(SMOKE_DITHER_EDGE);
    if (mip.format, mip.width, mip.height) != (4, edge, edge) {
        return Err(FORMAT.invalid("expected a 256 by 256 RGBA8888 smoke dither texture"));
    }
    let offset = pixels.len();
    pixels.extend(mip.data.as_chunks::<4>().0.iter().map(|pixel| pixel[0]));
    Ok(Some(NoiseImage {
        edge: SMOKE_DITHER_EDGE,
        offset,
    }))
}

fn read_sheet(
    package: &VpkArchive,
    path: &str,
    max_edge: u32,
    pixels: &mut Vec<u8>,
) -> Result<SpriteSheet> {
    read_sheet_with_images(package, path, max_edge, 1, pixels)
}

fn read_sheet_with_images(
    package: &VpkArchive,
    path: &str,
    max_edge: u32,
    images_per_frame: u32,
    pixels: &mut Vec<u8>,
) -> Result<SpriteSheet> {
    let (sheet, mip) = read_vtex_archive_sprite(package, path, max_edge)?;
    let encoding = match mip.format {
        2 => Encoding::Bc3,
        4 => Encoding::Rgba8,
        19 => Encoding::Bc6h,
        other => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(other)),
    };
    let texture = append_sprite(
        pixels,
        encoding,
        [VtexMip {
            width: mip.width,
            height: mip.height,
            data: mip.data,
        }],
    );
    Ok(SpriteSheet {
        texture,
        sequences: read_sequences(&sheet, images_per_frame)?,
    })
}

fn append_sprite(
    pixels: &mut Vec<u8>,
    encoding: Encoding,
    levels: impl IntoIterator<Item = VtexMip>,
) -> Texture {
    let mips = levels
        .into_iter()
        .map(|level| {
            let mip = Mip {
                offset: pixels.len(),
                length: level.data.len(),
                width: level.width,
                height: level.height,
            };
            pixels.extend(level.data);
            mip
        })
        .collect();
    Texture { encoding, mips }
}

pub fn validate_utility_sprites(bytes: &[u8]) -> Result<()> {
    let (manifest, data) = FORMAT.open::<Manifest>(bytes)?;
    manifest.check(data)
}

impl Manifest {
    fn check(&self, pixels: &[u8]) -> Result<()> {
        self.particles.check()?;
        let end = self.fire.check(pixels, 0, ATLAS_EDGE, Encoding::Bc3)?;
        let end = check_texture(&self.he_flare, pixels, end, FLARE_EDGE, Encoding::Bc3)?;
        if self.he_flare.mips.len() != 1
            || self.he_flare.mips[0].width != self.he_flare.mips[0].height
        {
            return Err(FORMAT.invalid("expected a square single-level HE flare"));
        }
        let end = self
            .molotov_outline
            .check(pixels, end, ATLAS_EDGE, Encoding::Bc3)?;
        let end = self
            .incendiary_outline
            .check(pixels, end, SQUARE_ATLAS_EDGE, Encoding::Bc6h)?;
        let end = self
            .molotov_center
            .check(pixels, end, SQUARE_ATLAS_EDGE, Encoding::Bc3)?;
        let end = self.fire_edge.check(pixels, end, false)?;
        let end = self.fire_filler.check(pixels, end, true)?;
        let edge = self.smoke_noise.edge;
        if self.smoke_noise.offset != end || !edge.is_power_of_two() || edge > SMOKE_NOISE_EDGE {
            return Err(FORMAT.invalid("invalid packed RG smoke noise volume"));
        }
        let end = end + 2 * usize::from(edge).pow(3);
        let end = self
            .incendiary_gas
            .check(pixels, end, ATLAS_EDGE, Encoding::Bc3)?;
        let end = self
            .ct_ignition_burst
            .check(pixels, end, SQUARE_ATLAS_EDGE, Encoding::Bc3)?;
        if !matches!(self.he_lens.encoding, Encoding::Bc3 | Encoding::Rgba8)
            || self.he_lens.mips.len() != 1
        {
            return Err(FORMAT.invalid("expected a single-level BC3 or RGBA8 HE lens"));
        }
        let mut end = check_texture(
            &self.he_lens,
            pixels,
            end,
            FLARE_EDGE,
            self.he_lens.encoding,
        )?;
        for (sheet, max_edge) in [
            (&self.he_fireball_smoke, SQUARE_ATLAS_EDGE),
            (&self.he_fireball_heat, FLARE_EDGE),
            (&self.he_fireball_flame, FLARE_EDGE),
        ] {
            let encoding = sheet.texture.encoding;
            if !matches!(encoding, Encoding::Bc3 | Encoding::Rgba8) {
                return Err(FORMAT.invalid("expected a BC3 or RGBA8 HE fireball sheet"));
            }
            end = sheet.check(pixels, end, max_edge, encoding)?;
        }
        let end = if let Some(image) = &self.smoke_dither {
            if image.offset != end
                || !image.edge.is_power_of_two()
                || image.edge > SMOKE_DITHER_EDGE
            {
                return Err(FORMAT.invalid("invalid packed R8 smoke dither image"));
            }
            end + usize::from(image.edge).pow(2)
        } else {
            end
        };
        let end = if let Some(sprite) = &self.flash_sprite {
            if sprite.mips.len() != 1 || sprite.mips[0].width != sprite.mips[0].height {
                return Err(FORMAT.invalid("expected a square single-level flash sprite"));
            }
            check_texture(sprite, pixels, end, FLASH_SPRITE_EDGE, Encoding::Bc1)?
        } else {
            end
        };
        if self.native.check(pixels, end)? != pixels.len() {
            return Err(FORMAT.invalid("unexpected trailing utility atlas data"));
        }
        Ok(())
    }
}

impl SpriteSheet {
    fn check(
        &self,
        pixels: &[u8],
        offset: usize,
        max_edge: u32,
        encoding: Encoding,
    ) -> Result<usize> {
        let end = check_texture(&self.texture, pixels, offset, max_edge, encoding)?;
        if !(1..=MAX_SEQUENCES).contains(&self.sequences.len()) {
            return Err(FORMAT.invalid("unexpected fire atlas data"));
        }
        let mut ids = HashSet::new();
        let mut frames = 0;
        for seq in &self.sequences {
            frames += seq.frames.len();
            if !ids.insert(seq.id)
                || !positive(seq.total_time)
                || !(1..=MAX_SEQUENCE_FRAMES).contains(&seq.frames.len())
                || frames > MAX_FRAMES
            {
                return Err(FORMAT.invalid("invalid sprite sequence"));
            }
            if !seq.frames.iter().any(|frame| positive(frame.duration)) {
                return Err(FORMAT.invalid("sprite sequence has no timed frames"));
            }
            for frame in &seq.frames {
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
                    return Err(FORMAT.invalid("invalid sprite frame"));
                }
            }
        }
        Ok(end)
    }
}

fn check_texture(
    texture: &Texture,
    pixels: &[u8],
    mut end: usize,
    max_edge: u32,
    expected: Encoding,
) -> Result<usize> {
    let Texture { encoding, mips } = texture;
    if *encoding != expected || !(1..=12).contains(&mips.len()) {
        return Err(FORMAT.invalid("invalid fire texture"));
    }

    for (i, mip) in mips.iter().enumerate() {
        if !(1..=max_edge).contains(&mip.width)
            || !(1..=max_edge).contains(&mip.height)
            || (i == 0
                && *encoding != Encoding::Rgba8
                && !(mip.width.is_multiple_of(4) && mip.height.is_multiple_of(4)))
            || mip.offset != end
            || mip.length != encoding.level_bytes(mip.width, mip.height)
        {
            return Err(FORMAT.invalid("invalid fire texture mip"));
        }
        if i > 0 {
            let previous = &mips[i - 1];
            if previous.width.max(previous.height) == 1
                || mip.width != (previous.width / 2).max(1)
                || mip.height != (previous.height / 2).max(1)
            {
                return Err(FORMAT.invalid("unexpected fire texture mip size"));
            }
        }
        FORMAT.view(pixels, mip.offset, mip.length)?;
        end += mip.length;
    }
    Ok(end)
}

fn positive(n: f32) -> bool {
    n.is_finite() && n > 0.0
}

/// All offsets are relative to their own field, including the three nested tables.
fn read_sequences(sheet: &[u8], images_per_frame: u32) -> Result<Vec<Sequence>> {
    let word = |at: usize| -> Result<u32> {
        let bytes = sheet
            .get(at..)
            .and_then(|b| b.first_chunk())
            .ok_or_else(|| FORMAT.invalid("truncated sprite sheet"))?;
        Ok(u32::from_le_bytes(*bytes))
    };
    let number = |at| word(at).map(f32::from_bits);
    let offset = |field| -> Result<usize> {
        let relative = word(field)?.cast_signed();
        field
            .checked_add_signed(relative as isize)
            .filter(|at| *at < sheet.len())
            .ok_or_else(|| FORMAT.invalid("sprite offset outside sheet"))
    };
    let table = |base: usize, count: usize, stride: usize| -> Result<_> {
        let end = base
            .checked_add(count * stride)
            .filter(|end| *end <= sheet.len())
            .ok_or_else(|| FORMAT.invalid("sprite table outside sheet"))?;
        Ok((base..end).step_by(stride))
    };
    let count = word(4)? as usize;
    if !(1..=MAX_SEQUENCES).contains(&count) {
        return Err(FORMAT.invalid("invalid sequence count"));
    }
    let mut sequences = Vec::with_capacity(count);
    let mut total_frames = 0;
    for seq in table(offset(0)?, count, 32)? {
        let id = word(seq)?;
        let [clamp, _alpha_crop, no_color, no_alpha] = word(seq + 4)?.to_le_bytes();
        if clamp > 1 || no_color != 0 || no_alpha != 0 {
            return Err(FORMAT.invalid("unsupported sprite sequence flags"));
        }
        let count = word(seq + 12)? as usize;
        if !(1..=MAX_SEQUENCE_FRAMES).contains(&count) || total_frames + count > MAX_FRAMES {
            return Err(FORMAT.invalid("invalid sprite frame count"));
        }
        total_frames += count;
        let mut frames = Vec::with_capacity(count);
        for frame in table(offset(seq + 8)?, count, 12)? {
            if word(frame + 8)? != images_per_frame {
                return Err(FORMAT.invalid("unexpected number of images in sprite frame"));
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
            frames.push(Frame {
                duration: number(frame)?,
                cropped: uv(image)?,
                uncropped: uv(image + 16)?,
            });
        }
        sequences.push(Sequence {
            id,
            clamp: clamp != 0,
            total_time: number(seq + 16)?,
            frames,
        });
    }
    Ok(sequences)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn sheet() -> Vec<u8> {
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
        let sequences = read_sequences(&sheet(), 1).unwrap();
        assert_eq!(sequences[0].id, 7);
        assert!(sequences[0].clamp);
        let frame = &sequences[0].frames[0];
        assert_eq!(frame.duration, 1.0);
        assert_eq!(frame.cropped, [0.25, 0.25, 0.5, 0.75]);
        assert_eq!(frame.uncropped, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn refuses_truncated_or_oversized_sheet_tables() {
        for n in 0..sheet().len() {
            assert!(read_sequences(&sheet()[..n], 1).is_err());
        }
        for (at, value) in [
            (0, i32::MIN.cast_unsigned()),
            (4, 65),
            (20, 1025),
            (44, i32::MAX.cast_unsigned()),
            (48, 2),
        ] {
            let mut bad = sheet();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(read_sequences(&bad, 1).is_err());
        }
    }

    #[test]
    fn rejects_an_invalid_crop_even_when_the_checksum_is_valid() {
        let texture = |offset, encoding: Encoding| Texture {
            encoding,
            mips: vec![Mip {
                width: 4,
                height: 4,
                offset,
                length: encoding.level_bytes(4, 4),
            }],
        };
        let sprite = |offset, encoding| {
            let mut sequences = read_sequences(&sheet(), 1).unwrap();
            // The main fire emitter selects authored sequences 0 through 2.
            sequences[0].id = 1;
            SpriteSheet {
                texture: texture(offset, encoding),
                sequences,
            }
        };
        let mut manifest = Manifest {
            native: NativeSprites::fixture(&mut Vec::new()),
            particles: ParticleProfiles::default(),
            smoke_noise: NoiseImage {
                edge: 2,
                offset: 144,
            },
            incendiary_gas: sprite(160, Encoding::Bc3),
            ct_ignition_burst: sprite(176, Encoding::Bc3),
            he_lens: texture(192, Encoding::Bc3),
            he_fireball_smoke: sprite(208, Encoding::Bc3),
            he_fireball_heat: sprite(224, Encoding::Bc3),
            he_fireball_flame: sprite(240, Encoding::Bc3),
            smoke_dither: Some(NoiseImage {
                edge: 2,
                offset: 256,
            }),
            flash_sprite: Some(texture(260, Encoding::Bc1)),
            fire: sprite(0, Encoding::Bc3),
            he_flare: texture(16, Encoding::Bc3),
            molotov_outline: sprite(32, Encoding::Bc3),
            incendiary_outline: sprite(48, Encoding::Bc6h),
            molotov_center: sprite(64, Encoding::Bc3),
            fire_edge: Snapshot {
                count: 1,
                positions: 80,
                normals: 92,
                radii: 104,
                opacity: None,
                scratch: None,
            },
            fire_filler: Snapshot {
                count: 1,
                positions: 108,
                normals: 120,
                radii: 132,
                opacity: Some(136),
                scratch: Some(140),
            },
        };
        let wrap = |m: &mut Manifest| {
            let mut data = vec![0; 80];
            data.extend(
                [
                    2.0_f32, 3.0, 4.0, 0.0, 1.0, 0.0, 2.0, -1.0, 4.0, 7.0, 1.0, 0.0, 0.0, 8.0,
                    0.25, 3.0,
                ]
                .into_iter()
                .flat_map(f32::to_le_bytes),
            );
            data.extend(0..16);
            data.extend([0; 96]);
            if m.smoke_dither.is_some() {
                data.extend([0, 85, 170, 255]);
            }
            if m.flash_sprite.is_some() {
                data.extend([0; 8]);
            }
            m.native = NativeSprites::fixture(&mut data);
            FORMAT.seal(m, data, FORMAT.limit).unwrap()
        };
        manifest.incendiary_outline.sequences[0].frames[0].cropped = [0.5; 4];
        let fixture = wrap(&mut manifest);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/utility_sprites.vspr");
        if std::env::var_os("VIBE_WRITE_FIXTURE").is_some() {
            std::fs::write(&path, &fixture).unwrap();
        }
        assert_eq!(fixture, std::fs::read(path).unwrap());
        validate_utility_sprites(&fixture).unwrap();
        let mut dither = manifest.smoke_dither.take().unwrap();
        let flash = manifest.flash_sprite.take();
        let no_core = wrap(&mut manifest);
        validate_utility_sprites(&no_core).expect("installed without core");
        let (_, data) = FORMAT.open::<Manifest>(&no_core).unwrap();
        let mut missing_field = serde_json::to_value(&manifest).unwrap();
        missing_field.as_object_mut().unwrap().remove("smokeDither");
        let missing_field = FORMAT
            .seal(&missing_field, data.to_vec(), FORMAT.limit)
            .unwrap();
        assert!(validate_utility_sprites(&missing_field).is_err());
        manifest.flash_sprite = flash;
        dither.offset -= 1;
        manifest.smoke_dither = Some(dither);
        assert!(validate_utility_sprites(&wrap(&mut manifest)).is_err());
        manifest.smoke_dither.as_mut().unwrap().offset += 1;
        manifest.fire_filler.opacity = Some(manifest.fire_filler.radii);
        assert!(validate_utility_sprites(&wrap(&mut manifest)).is_err());
        manifest.fire_filler.opacity = Some(136);
        manifest.incendiary_outline.texture.encoding = Encoding::Bc3;
        assert!(validate_utility_sprites(&wrap(&mut manifest)).is_err());
        manifest.incendiary_outline.texture.encoding = Encoding::Bc6h;
        manifest.molotov_outline.sequences[0].frames[0].uncropped[2] = 0.4;
        assert!(validate_utility_sprites(&wrap(&mut manifest)).is_err());
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn loads_installed_utility_sprites() {
        let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
        let bytes = build_utility_sprites(&store).unwrap();
        validate_utility_sprites(&bytes).unwrap();
        let (manifest, pixels) = FORMAT.open::<Manifest>(&bytes).unwrap();
        if store.engine_package_path().unwrap().is_some() {
            let dither = manifest.smoke_dither.as_ref().unwrap();
            assert_eq!(dither.edge, 256);
            let flash = &manifest.flash_sprite.as_ref().unwrap().mips[0];
            assert_eq!(flash.offset, dither.offset + 65_536);
            assert_eq!(manifest.native.first_offset(), flash.offset + flash.length);
        } else {
            assert!(manifest.smoke_dither.is_none());
        }
        assert_eq!(manifest.smoke_noise.edge, 128);
        assert_eq!(manifest.incendiary_gas.texture.mips[0].width, 2048);
        assert_eq!(manifest.ct_ignition_burst.texture.mips.len(), 1);
        assert_eq!(manifest.ct_ignition_burst.texture.mips[0].width, 1024);
        assert_eq!(manifest.ct_ignition_burst.texture.mips[0].height, 1024);
        assert!((0..8).all(|id| {
            manifest
                .ct_ignition_burst
                .sequences
                .iter()
                .any(|s| s.id == id)
        }));
        let lens = &manifest.he_lens;
        assert_eq!(lens.encoding, Encoding::Bc3);
        assert_eq!((lens.mips[0].width, lens.mips[0].height), (256, 256));
        for (sheet, width, height, frames) in [
            (&manifest.he_fireball_smoke, 1024, 1024, 32),
            (&manifest.he_fireball_heat, 512, 256, 16),
            (&manifest.he_fireball_flame, 512, 256, 16),
        ] {
            assert_eq!(sheet.texture.encoding, Encoding::Rgba8);
            assert_eq!(sheet.texture.mips.len(), 1);
            let mip = &sheet.texture.mips[0];
            assert_eq!((mip.width, mip.height), (width, height));
            assert_eq!(sheet.sequences.len(), 5);
            assert!(sheet.sequences.iter().all(|s| s.frames.len() == frames));
        }
        assert!((0..8).all(|id| manifest.incendiary_gas.sequences.iter().any(|s| s.id == id)));
        assert_eq!(manifest.fire.texture.mips[0].width, 2048);
        assert_eq!(manifest.fire.texture.mips[0].height, 1024);
        assert_eq!(
            (
                manifest.he_flare.mips[0].width,
                manifest.he_flare.mips[0].height
            ),
            (512, 512)
        );
        assert_eq!(
            manifest
                .fire
                .sequences
                .iter()
                .map(|s| s.frames.len())
                .collect::<Vec<_>>(),
            [32, 33, 33, 33]
        );
        assert_eq!(manifest.molotov_outline.texture.mips[0].width, 2048);
        assert_eq!(manifest.molotov_outline.sequences.len(), 4);
        assert_eq!(manifest.incendiary_outline.texture.mips[0].width, 1024);
        assert_eq!(manifest.incendiary_outline.sequences.len(), 7);
        let center = &manifest.molotov_center;
        assert_eq!(
            (center.texture.mips[0].width, center.texture.mips[0].height),
            (1024, 1024)
        );
        assert_eq!(
            center
                .sequences
                .iter()
                .map(|s| s.total_time)
                .collect::<Vec<_>>(),
            [17.0, 19.0, 19.0, 18.0]
        );
        assert_eq!(manifest.fire_edge.count, 177);
        assert_eq!(manifest.fire_filler.count, 285);
        println!(
            "VSPR v{}: {} bytes ({} payload bytes)",
            FORMAT.version,
            bytes.len(),
            pixels.len()
        );
        manifest.native.print_report();
        if let Some(out) = std::env::var_os("VIBE_UTILITY_SPRITES_OUT") {
            std::fs::write(out, &bytes).unwrap();
        }
    }
}
