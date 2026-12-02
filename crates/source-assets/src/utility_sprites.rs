//! The animated ground fire atlas and the HE main flash sprite. The compiled SHEET layout
//! follows Source 2 Viewer v21.1, Texture.GetSpriteSheetData (see ../licenses/ValveResourceFormat-MIT.txt).
//! Frame durations are relative display times. UVs are normalized, with V growing down.
//! The unclipped rectangle positions the frame on its particle. Only its cropped region has image data.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{
    Cs2AssetStore, Result, SourceAssetError, VtexEncoding, VtexMipChain,
    container::{Encoding, Format, Mip, Texture},
    decode_vtex_mip_chain,
    vtex::{decode_vtex_atlas_chain, vtex_sprite_sheet},
};

pub const UTILITY_SPRITES_REVISION: u32 = 1;
pub const UTILITY_SPRITES_MAX_BYTES: usize = 8 * 1024 * 1024;
const FORMAT: Format = Format {
    magic: *b"VSPR",
    version: 1,
    limit: UTILITY_SPRITES_MAX_BYTES,
    label: "utility sprites",
    bytes_label: "utility sprite bytes",
};
const FIRE_TEXTURE: &str = "materials/particle/fire_small_sim/fire_small_sim_b.vtex_c";
const HE_FLARE_TEXTURE: &str = "materials/particle/particle_flares/particle_flare_001.vtex_c";
const FLARE_EDGE: u32 = 512;
const ATLAS_EDGE: u32 = 2048;
const MAX_SEQUENCES: usize = 64;
const MAX_SEQUENCE_FRAMES: usize = 1024;
const MAX_FRAMES: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    texture: Texture,
    he_flare: Texture,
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
    let source = package.read(FIRE_TEXTURE)?;
    let sequences = read_sequences(vtex_sprite_sheet(&source)?)?;
    let mut pixels = Vec::new();
    let texture = append_sprite(&mut pixels, decode_vtex_atlas_chain(&source, ATLAS_EDGE)?)?;
    let flare = package.read(HE_FLARE_TEXTURE)?;
    let he_flare = append_sprite(&mut pixels, decode_vtex_mip_chain(&flare, FLARE_EDGE)?)?;
    let manifest = Manifest {
        texture,
        he_flare,
        sequences,
    };
    manifest.check(&pixels)?;
    FORMAT.seal(&manifest, pixels, FORMAT.limit)
}

fn append_sprite(pixels: &mut Vec<u8>, chain: VtexMipChain) -> Result<Texture> {
    if chain.encoding != VtexEncoding::Bc3 {
        return Err(FORMAT.invalid("expected a BC3 sprite texture"));
    }
    let mut mips = Vec::with_capacity(chain.mips.len());
    for level in chain.mips {
        mips.push(Mip {
            offset: pixels.len(),
            length: level.data.len(),
            width: level.width,
            height: level.height,
        });
        pixels.extend(level.data);
    }
    Ok(Texture {
        encoding: Encoding::Bc3,
        mips,
    })
}

pub fn validate_utility_sprites(bytes: &[u8]) -> Result<()> {
    let (manifest, data) = FORMAT.open::<Manifest>(bytes)?;
    manifest.check(data)
}

impl Manifest {
    fn check(&self, pixels: &[u8]) -> Result<()> {
        let end = check_texture(&self.texture, pixels, 0, ATLAS_EDGE)?;
        let end = check_texture(&self.he_flare, pixels, end, FLARE_EDGE)?;
        if self.he_flare.mips.len() != 1
            || self.he_flare.mips[0].width != self.he_flare.mips[0].height
        {
            return Err(FORMAT.invalid("expected a square single-level HE flare"));
        }
        if end != pixels.len() || !(1..=MAX_SEQUENCES).contains(&self.sequences.len()) {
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
            for frame in &seq.frames {
                let [x, y, right, bottom] = frame.cropped;
                let [u, v, max_u, max_v] = frame.uncropped;
                if !(positive(frame.duration)
                    && frame.cropped.iter().all(|n| (0.0..=1.0).contains(n))
                    && frame.uncropped.iter().all(|n| n.is_finite())
                    && x < right
                    && y < bottom
                    && u <= x
                    && v <= y
                    && max_u >= right
                    && max_v >= bottom)
                {
                    return Err(FORMAT.invalid("invalid sprite frame"));
                }
            }
        }
        Ok(())
    }
}

fn check_texture(texture: &Texture, pixels: &[u8], mut end: usize, max_edge: u32) -> Result<usize> {
    let Texture { encoding, mips } = texture;
    if *encoding != Encoding::Bc3 || !(1..=12).contains(&mips.len()) {
        return Err(FORMAT.invalid("invalid fire texture"));
    }

    for (i, mip) in mips.iter().enumerate() {
        if !(1..=max_edge).contains(&mip.width)
            || !(1..=max_edge).contains(&mip.height)
            || (i == 0 && !(mip.width.is_multiple_of(4) && mip.height.is_multiple_of(4)))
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
fn read_sequences(sheet: &[u8]) -> Result<Vec<Sequence>> {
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
            if word(frame + 8)? != 1 {
                return Err(FORMAT.invalid("expected one colour image per sprite frame"));
            }
            let image = offset(frame + 4)?;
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

    fn sheet() -> Vec<u8> {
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
        let sequences = read_sequences(&sheet()).unwrap();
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
            assert!(read_sequences(&sheet()[..n]).is_err());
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
            assert!(read_sequences(&bad).is_err());
        }
    }

    #[test]
    fn rejects_an_invalid_crop_even_when_the_checksum_is_valid() {
        let mut manifest = Manifest {
            sequences: read_sequences(&sheet()).unwrap(),
            he_flare: Texture {
                encoding: Encoding::Bc3,
                mips: vec![Mip {
                    width: 4,
                    height: 4,
                    offset: 16,
                    length: 16,
                }],
            },
            texture: Texture {
                encoding: Encoding::Bc3,
                mips: vec![Mip {
                    width: 4,
                    height: 4,
                    offset: 0,
                    length: 16,
                }],
            },
        };
        let wrap = |m: &Manifest| FORMAT.seal(m, vec![0; 32], FORMAT.limit).unwrap();
        let fixture = wrap(&manifest);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/utility_sprites.vspr");
        if std::env::var_os("VIBE_WRITE_FIXTURE").is_some() {
            std::fs::write(&path, &fixture).unwrap();
        }
        assert_eq!(fixture, std::fs::read(path).unwrap());
        validate_utility_sprites(&fixture).unwrap();
        manifest.sequences[0].frames[0].uncropped[2] = 0.4;
        assert!(validate_utility_sprites(&wrap(&manifest)).is_err());
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn loads_installed_fire_sprite_sheet() {
        let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
        let bytes = build_utility_sprites(&store).unwrap();
        validate_utility_sprites(&bytes).unwrap();
        let (manifest, _) = FORMAT.open::<Manifest>(&bytes).unwrap();
        assert_eq!(manifest.texture.mips[0].width, 2048);
        assert_eq!(manifest.texture.mips[0].height, 1024);
        assert_eq!(
            (
                manifest.he_flare.mips[0].width,
                manifest.he_flare.mips[0].height
            ),
            (512, 512)
        );
        assert_eq!(
            manifest
                .sequences
                .iter()
                .map(|s| s.frames.len())
                .collect::<Vec<_>>(),
            [32, 33, 33, 33]
        );
        if let Some(out) = std::env::var_os("VIBE_UTILITY_SPRITES_OUT") {
            std::fs::write(out, &bytes).unwrap();
        }
    }
}
