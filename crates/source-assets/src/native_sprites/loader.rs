use crate::{
    Encoding, NativeMip, NativeTexture, Resource, Result, SourceAssetError, VpkArchive, VtexMip,
    decode_vtex_to_browser_image,
    vtex::{
        read_rgba_volume, read_vtex_archive_level, read_vtex_archive_rgba_level,
        read_vtex_archive_sprite, read_vtex_level,
    },
};

use super::{NativeNoiseTexture2d, NativeNoiseVolume3d, NativeSpriteSheet, sheet::read_sequences};

const SMOKE_NOISE_EDGE: u16 = 128;
const SMOKE_DITHER: &str = "textures/dev/blue_noise_256.vtex_c";
const SMOKE_DITHER_EDGE: u16 = 256;
const FLASH_SPRITE: &str = "materials/particle/particle_flares/aircraft_blue.vtex_c";
const FLASH_SPRITE_EDGE: u32 = 256;
const BLOOD_TILE: u32 = 512;

pub(super) fn read_smoke_noise(bytes: &[u8]) -> Result<NativeNoiseVolume3d> {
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
pub(super) fn read_smoke_dither(core: Option<&VpkArchive>) -> Result<Option<NativeNoiseTexture2d>> {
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

pub(super) fn read_flash_sprite(core: Option<&VpkArchive>) -> Result<Option<NativeTexture>> {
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
        linear: false,
        encoding: Encoding::Bc1,
        mips: vec![NativeMip {
            width: mip.width,
            height: mip.height,
            data: mip.data,
        }],
    }))
}

pub(super) fn read_sheet(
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
            linear: false,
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

pub(super) fn read_rgba_texture(package: &VpkArchive, path: &str) -> Result<NativeTexture> {
    let level = read_vtex_archive_rgba_level(package, path, u32::MAX)?;
    Ok(NativeTexture {
        linear: false,
        encoding: Encoding::Rgba8,
        mips: vec![NativeMip {
            width: level.width,
            height: level.height,
            data: level.data,
        }],
    })
}

pub(super) fn read_bc7_texture(
    package: &VpkArchive,
    path: &str,
    min_edge: u32,
) -> Result<NativeTexture> {
    let level = read_vtex_archive_level(package, path, min_edge)?;
    if level.format != 20 {
        return Err(invalid_texture(format!("expected BC7 in {path}")));
    }
    Ok(NativeTexture {
        linear: false,
        encoding: Encoding::Bc7,
        mips: vec![NativeMip {
            width: level.width,
            height: level.height,
            data: level.data,
        }],
    })
}

pub(super) fn read_blood_tile(package: &VpkArchive, path: &str) -> Result<NativeTexture> {
    let texture = read_bc7_texture(package, path, BLOOD_TILE)?;
    let mip = &texture.mips[0];
    if (mip.width, mip.height) != (BLOOD_TILE, BLOOD_TILE) {
        return Err(invalid_texture(format!(
            "expected a 512-square BC7 mip in {path}"
        )));
    }
    Ok(texture)
}

pub(super) fn read_png_texture(package: &VpkArchive, path: &str) -> Result<NativeTexture> {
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
        linear: false,
        encoding: Encoding::Rgba8,
        mips: vec![NativeMip {
            width: frame.width,
            height: frame.height,
            data,
        }],
    })
}

pub(super) fn texture_from_vtex_mips(
    encoding: Encoding,
    levels: impl IntoIterator<Item = VtexMip>,
) -> NativeTexture {
    NativeTexture {
        linear: false,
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

pub(super) fn invalid_texture(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidCompiledTexture {
        offset: 0,
        message: message.into(),
    }
}
