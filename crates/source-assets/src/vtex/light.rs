use std::ops::Range;

use crate::{Result, SourceAssetError};

use super::{
    Shape, TextureMetadata, VtexBlockFormat, VtexBlocks, VtexCube, VtexDecodeLimits,
    archive::{texture_prefix, whole},
    browser::decode_pixels,
    header::{
        enforce_limit, invalid_texture, level_bytes, level_depth, level_size, mip_range,
        parse_resource, parse_texture_metadata, read_mip, validate_payload_length,
    },
};

/// The largest stored level of a lightmap whose edges are at most `max_edge`.
/// Larger levels are not unpacked: shipped lightmaps declare 8192 texels a
/// side.
pub(crate) fn read_vtex_lightmap(bytes: &[u8], max_edge: u32) -> Result<VtexBlocks> {
    lightmap_level(bytes, bytes.len(), whole(bytes), max_edge)
}

/// [`read_vtex_lightmap`] read as [`super::material_chain`] is.
pub(crate) fn lightmap_level(
    head: &[u8],
    length: usize,
    read: impl FnOnce(Range<usize>) -> Result<Vec<u8>>,
    max_edge: u32,
) -> Result<VtexBlocks> {
    read_light_blocks(head, length, read, Shape::OneLayer, usize::MAX, |texture| {
        let edge = |level| {
            let (width, height) = level_size(texture, level);
            width.max(height)
        };
        (0..texture.mip_levels)
            .find(|&level| edge(level) <= max_edge)
            .ok_or_else(|| SourceAssetError::LimitExceeded {
                kind: "smallest stored lightmap edge",
                actual: u64::from(edge(texture.mip_levels - 1)),
                limit: u64::from(max_edge),
            })
    })
}

/// The stored levels of an unsigned BC6H cube whose faces are at most
/// `max_edge` wide, down to faces of one block.
pub(crate) fn read_vtex_cube(bytes: &[u8], max_edge: u32) -> Result<VtexCube> {
    let limits = VtexDecodeLimits::default();
    enforce_limit(
        "compiled texture input",
        bytes.len(),
        limits.max_resource_size,
    )?;
    let data = parse_resource(bytes, limits)?;
    let texture = parse_texture_metadata(bytes, data, limits, Shape::Cube)?;
    if texture.format != 19 {
        return Err(SourceAssetError::UnsupportedCompiledTextureFormat(
            texture.format,
        ));
    }
    if texture.width != texture.height {
        return Err(invalid_texture(
            texture.payload_offset,
            "cube faces are not square",
        ));
    }
    validate_payload_length(bytes.len(), &texture)?;
    let edge = |level: u8| level_size(&texture, level).0;
    let levels = (0..texture.mip_levels)
        .filter(|&level| edge(level) <= max_edge && edge(level) >= 4)
        .collect::<Vec<_>>();
    let Some(&base) = levels.first() else {
        return Err(SourceAssetError::LimitExceeded {
            kind: "smallest stored cube face edge",
            actual: u64::from(edge(texture.mip_levels - 1)),
            limit: u64::from(max_edge),
        });
    };
    let levels = levels
        .into_iter()
        .map(|level| {
            enforce_limit(
                "cube texture level",
                level_bytes(&texture, level)?,
                limits.max_resource_size,
            )?;
            read_mip(bytes, &texture, level).map(std::borrow::Cow::into_owned)
        })
        .collect::<Result<_>>()?;
    Ok(VtexCube {
        size: edge(base),
        levels,
    })
}

/// All slices of the largest level of a volume texture, such as a light probe
/// atlas. One that takes more than `max_bytes` is refused before it is
/// unpacked.
pub(crate) fn read_vtex_volume(bytes: &[u8], max_bytes: usize) -> Result<VtexBlocks> {
    read_light_blocks(
        bytes,
        bytes.len(),
        whole(bytes),
        Shape::Volume,
        max_bytes,
        |_| Ok(0),
    )
}

/// Read the base level of an RGBA8888 volume with known cubic dimensions.
pub(crate) fn read_rgba_volume(bytes: &[u8], edge: u16) -> Result<Vec<u8>> {
    let (dimensions, data) = read_color_volume(bytes, edge)?;
    if dimensions != [u32::from(edge); 3] {
        return Err(invalid_texture(0, "unexpected RGBA volume dimensions"));
    }
    Ok(data)
}

/// A bounded linear RGBA volume, with slices in increasing texture Z.
pub(crate) fn read_color_volume(bytes: &[u8], max_edge: u16) -> Result<([u32; 3], Vec<u8>)> {
    let limits = VtexDecodeLimits::default();
    enforce_limit(
        "compiled texture input",
        bytes.len(),
        limits.max_resource_size,
    )?;
    let resource = parse_resource(bytes, limits)?;
    let volume = parse_texture_metadata(bytes, resource, limits, Shape::Volume)?;
    if [volume.width, volume.height, volume.depth]
        .into_iter()
        .any(|size| size == 0 || size > max_edge)
    {
        return Err(invalid_texture(
            volume.payload_offset,
            "unexpected color volume dimensions",
        ));
    }
    let dimensions = [volume.width, volume.height, volume.depth].map(u32::from);
    let texels = dimensions.iter().product::<u32>() as usize;
    enforce_limit("color volume texels", texels, 64 * 64 * 256)?;
    validate_payload_length(bytes.len(), &volume)?;
    let level = read_mip(bytes, &volume, 0)?;
    if volume.format == 4 {
        return Ok((dimensions, level.into_owned()));
    }
    let slice = level.len() / usize::from(volume.depth);
    let mut data = Vec::with_capacity(texels * 4);
    for image in level.chunks_exact(slice) {
        data.extend(decode_pixels(
            volume.format,
            usize::from(volume.width),
            usize::from(volume.height),
            image,
        )?);
    }
    Ok((dimensions, data))
}

fn read_light_blocks(
    head: &[u8],
    length: usize,
    read: impl FnOnce(Range<usize>) -> Result<Vec<u8>>,
    shape: Shape,
    max_level_bytes: usize,
    choose: impl Fn(&TextureMetadata) -> Result<u8>,
) -> Result<VtexBlocks> {
    let limits = VtexDecodeLimits::default();
    enforce_limit("compiled texture input", length, limits.max_resource_size)?;
    let data = parse_resource(head, limits)?;
    let texture = parse_texture_metadata(head, data, limits, shape)?;
    let format = match texture.format {
        19 => VtexBlockFormat::Bc6h,
        20 => VtexBlockFormat::Bc7,
        21 => VtexBlockFormat::Bc5,
        27 => VtexBlockFormat::Bc4,
        other => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(other)),
    };
    let edge = texture.width.max(texture.height);
    if texture.width == 0 || texture.height == 0 || texture.depth == 0 {
        return Err(invalid_texture(
            texture.payload_offset,
            "texture dimensions must be non-zero",
        ));
    }
    if edge > limits.max_dimension {
        return Err(SourceAssetError::LimitExceeded {
            kind: "compiled texture dimension",
            actual: u64::from(edge),
            limit: u64::from(limits.max_dimension),
        });
    }
    validate_payload_length(length, &texture)?;
    let level = choose(&texture)?;
    enforce_limit(
        "light texture level",
        level_bytes(&texture, level)?,
        limits.max_resource_size.min(max_level_bytes),
    )?;
    let (width, height) = level_size(&texture, level);
    let range = mip_range(&texture, level)?;
    let bytes = texture_prefix(head, range.end, read)?;
    Ok(VtexBlocks {
        format,
        width,
        height,
        depth: level_depth(&texture, level),
        data: read_mip(&bytes, &texture, level)?.into_owned(),
    })
}
