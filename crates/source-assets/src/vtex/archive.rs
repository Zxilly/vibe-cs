use std::{borrow::Cow, ops::Range};

use crate::{Result, SourceAssetError, VpkArchive};

use super::{
    Shape, TextureUse, VtexDecodeLimits, VtexLevel, VtexMip,
    browser::{decode_material_pixels, decode_pixels},
    header::{
        enforce_limit, invalid_texture, level_size, mip_range, parse_resource,
        parse_texture_metadata, read_u32, require_range, unpack_mip, usize_from_u32,
        validate_payload_length, validate_texture_shape,
    },
    material::{bounded_level, validate_material_texture},
};

/// The smallest stored level of a two-dimensional texture whose larger edge is
/// at least `min_edge`, or the largest level when none is. Its texels are left
/// as stored, so that a reader that samples few of them decodes only those.
pub(crate) fn read_vtex_archive_level(
    archive: &VpkArchive,
    path: &str,
    min_edge: u32,
) -> Result<VtexLevel> {
    let (entry, prefix, length) = archive_texture_header(archive, path)?;
    read_flat_level(&prefix, length, min_edge, |range| {
        match prefix.get(range.clone()) {
            Some(bytes) => Ok(bytes.to_vec()),
            None => archive.read_range(entry, range),
        }
    })
}

pub(crate) fn archive_texture_header<'a>(
    archive: &'a VpkArchive,
    path: &str,
) -> Result<(&'a crate::VpkEntry, Vec<u8>, usize)> {
    let entry = archive
        .entry(path)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(path.to_owned()))?;
    let length = usize::try_from(entry.total_size())
        .map_err(|_| SourceAssetError::ArithmeticOverflow("compiled texture input"))?;
    let limits = VtexDecodeLimits::default();
    enforce_limit("compiled texture input", length, limits.max_resource_size)?;
    // Most headers and tiny mip levels share the first filesystem page.
    let mut prefix = archive.read_range(entry, 0..length.min(4096))?;
    let metadata_end = usize_from_u32(read_u32(&prefix, 0)?, 0)?;
    if metadata_end > prefix.len() {
        prefix.extend(archive.read_range(entry, prefix.len()..metadata_end)?);
    }
    Ok((entry, prefix, length))
}

pub(crate) struct VtexSprite {
    pub sheet: Vec<u8>,
    pub format: u8,
    pub mips: Vec<VtexMip>,
    pub atlas_size: [u16; 2],
    pub motion_vector_distance: i16,
}

/// Keep the authored mip chain starting at the requested resolution. The smaller
/// levels precede it in the package, so larger unused mips need no IO.
pub(crate) fn read_vtex_archive_sprite(
    archive: &VpkArchive,
    path: &str,
    max_edge: u32,
) -> Result<VtexSprite> {
    let (entry, prefix, length) = archive_texture_header(archive, path)?;
    let limits = VtexDecodeLimits::default();
    let data = parse_resource(&prefix, limits)?;
    let texture = parse_texture_metadata(&prefix, data, limits, Shape::Flat)?;
    validate_texture_shape(&texture, limits)?;
    validate_material_texture(&prefix, &texture, TextureUse::Atlas, length, false)?;
    let sheet = texture
        .sprite_sheet
        .as_ref()
        .ok_or_else(|| invalid_texture(data.offset, "missing sprite sheet"))?;
    let level = (0..texture.mip_levels)
        .find(|&level| {
            let (width, height) = level_size(&texture, level);
            width.max(height) <= max_edge
        })
        .unwrap_or(texture.mip_levels - 1);
    let (width, height) = level_size(&texture, level);
    let range = mip_range(&texture, level)?;
    let stored = archive.read_range(entry, range.clone())?;
    let pixels = unpack_mip(Cow::Owned(stored), &texture, level, range.start)?.into_owned();
    let (format, mips) = match texture.format {
        format @ (2 | 19 | 27) if width.max(height) <= max_edge => {
            let mut mips = vec![VtexMip {
                width,
                height,
                data: pixels,
            }];
            for smaller in level + 1..texture.mip_levels {
                let (width, height) = level_size(&texture, smaller);
                let range = mip_range(&texture, smaller)?;
                let stored = archive.read_range(entry, range.clone())?;
                let data = unpack_mip(Cow::Owned(stored), &texture, smaller, range.start)?;
                mips.push(VtexMip {
                    width,
                    height,
                    data: data.into_owned(),
                });
            }
            (format, mips)
        }
        // HE fireballs ship as single-level BC1 and BC7 atlases. Resize the
        // complete image so the authored normalized frame rectangles still apply.
        format @ (1 | 2 | 4 | 20) => {
            let data = decode_material_pixels(format, width as usize, height as usize, &pixels)?;
            let mip = bounded_level::<4>(
                &VtexMip {
                    width,
                    height,
                    data,
                },
                max_edge,
            );
            (4, vec![mip])
        }
        format => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(format)),
    };
    Ok(VtexSprite {
        sheet: prefix[sheet.clone()].to_vec(),
        format,
        mips,
        atlas_size: [texture.width, texture.height],
        motion_vector_distance: texture.motion_vector_distance,
    })
}

pub(crate) fn read_vtex_archive_rgba_level(
    archive: &VpkArchive,
    name: &str,
    min_edge: u32,
) -> Result<VtexLevel> {
    let path = if name.ends_with("_c") {
        name.to_owned()
    } else {
        format!("{name}_c")
    };
    let mut level = read_vtex_archive_level(archive, &path, min_edge)?;
    level.data = decode_pixels(
        level.format,
        level.width as usize,
        level.height as usize,
        &level.data,
    )?;
    level.format = 4;
    Ok(level)
}

pub(crate) fn read_vtex_level(bytes: &[u8], min_edge: u32) -> Result<VtexLevel> {
    read_flat_level(bytes, bytes.len(), min_edge, whole(bytes))
}

pub(crate) fn sprite_sheet_extra(bytes: &[u8]) -> Result<Option<&[u8]>> {
    let limits = VtexDecodeLimits::default();
    let data = parse_resource(bytes, limits)?;
    let texture = parse_texture_metadata(bytes, data, limits, Shape::Flat)?;
    Ok(texture.sprite_sheet.map(|range| &bytes[range]))
}

/// The reader of a texture that is at hand whole.
pub(super) fn whole(bytes: &[u8]) -> impl FnOnce(Range<usize>) -> Result<Vec<u8>> + '_ {
    |range| Ok(require_range(bytes, range.start, range.len())?.to_vec())
}

/// The first `end` bytes of a texture that starts with `head`. They are read
/// from the start, so a package checks a texture used whole against its CRC.
pub(super) fn texture_prefix(
    head: &[u8],
    end: usize,
    read: impl FnOnce(Range<usize>) -> Result<Vec<u8>>,
) -> Result<Cow<'_, [u8]>> {
    match head.get(..end) {
        Some(bytes) => Ok(Cow::Borrowed(bytes)),
        None => read(0..end).map(Cow::Owned),
    }
}

fn read_flat_level(
    bytes: &[u8],
    length: usize,
    min_edge: u32,
    read: impl FnOnce(Range<usize>) -> Result<Vec<u8>>,
) -> Result<VtexLevel> {
    let limits = VtexDecodeLimits::default();
    enforce_limit("compiled texture input", length, limits.max_resource_size)?;
    let data = parse_resource(bytes, limits)?;
    let texture = parse_texture_metadata(bytes, data, limits, Shape::Flat)?;
    validate_texture_shape(&texture, limits)?;
    validate_payload_length(length, &texture)?;
    let level = (0..texture.mip_levels)
        .rev()
        .find(|&level| {
            let (width, height) = level_size(&texture, level);
            width.max(height) >= min_edge
        })
        .unwrap_or(0);
    let (width, height) = level_size(&texture, level);
    let range = mip_range(&texture, level)?;
    let stored = read(range.clone())?;
    Ok(VtexLevel {
        format: texture.format,
        width,
        height,
        data: unpack_mip(Cow::Owned(stored), &texture, level, range.start)?.into_owned(),
    })
}
