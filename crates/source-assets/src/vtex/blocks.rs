//! The baked light textures a world ships (lightmaps, probe volumes) and sky
//! cubes, their blocks handed on as stored.
use super::{
    Shape, TextureBytes, TextureMetadata, VtexDecodeLimits, VtexFormat, enforce_limit,
    invalid_texture, level_bytes, level_depth, level_size, levels_end, open_texture, read_mip,
    validate_payload_length,
};
use crate::{Result, SourceAssetError};

/// Block formats of the textures the world's light baker writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VtexBlockFormat {
    /// Unsigned HDR colour, 16 bytes a block.
    Bc6h,
    Bc7,
    /// One channel, 8 bytes a block.
    Bc4,
    /// Two channels: a `Bc4` block for each.
    Bc5,
}

/// One stored level of a baked light texture, its blocks as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VtexBlocks {
    pub(crate) format: VtexBlockFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Slices that follow each other in `data`.
    pub(crate) depth: u32,
    pub(crate) data: Vec<u8>,
}

/// The largest stored level of a lightmap whose edges are at most `max_edge`.
/// Larger levels are not read: shipped lightmaps declare 8192 texels a side,
/// and their largest level is most of the file.
pub(crate) fn read_vtex_lightmap(source: impl TextureBytes, max_edge: u32) -> Result<VtexBlocks> {
    read_light_blocks(source, Shape::OneLayer, usize::MAX, |texture| {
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

/// Block formats of a sky cube.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VtexCubeFormat {
    /// Unsigned HDR.
    Bc6h,
    /// DXT1, colour in sRGB.
    Bc1,
}

/// The levels of a cube, their blocks as stored.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VtexCube {
    pub(crate) format: VtexCubeFormat,
    /// Face edge of the texture's largest level, which may not be kept.
    pub(crate) source_size: u32,
    /// Face edge of the first level.
    pub(crate) size: u32,
    /// Largest first; each holds its six faces, +X -X +Y -Y +Z -Z.
    pub(crate) levels: Vec<Vec<u8>>,
    /// An environment map's radiance in spherical harmonics, nine
    /// coefficients a channel, red first.
    pub(crate) radiance: Option<[f32; 27]>,
}

/// The stored levels of cube `layer` of an unsigned BC6H or a DXT1 cube
/// texture whose faces are at most `max_edge` wide, down to faces of one
/// block. A sky is one cube, BC6H but for a few DXT1 ones; the environment
/// maps of a world are an array of BC6H cubes.
pub(crate) fn read_vtex_cube(bytes: &[u8], layer: u16, max_edge: u32) -> Result<VtexCube> {
    let limits = VtexDecodeLimits::default();
    let (_, texture) = open_texture(&mut { bytes }, limits, Shape::Cube)?;
    let format = match texture.format {
        VtexFormat::Bc6h => VtexCubeFormat::Bc6h,
        VtexFormat::Dxt1 => VtexCubeFormat::Bc1,
        other => return Err(other.unsupported()),
    };
    if texture.width != texture.height {
        return Err(invalid_texture(
            texture.payload_offset,
            "cube faces are not square",
        ));
    }
    if layer >= texture.depth {
        return Err(invalid_texture(
            texture.payload_offset,
            format!("cube {layer} of {} is asked for", texture.depth),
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
    // Within a level the cubes follow each other, six faces each.
    let cubes = usize::from(texture.depth);
    let levels = levels
        .into_iter()
        .map(|level| {
            enforce_limit(
                "cube texture level",
                level_bytes(&texture, level)?,
                limits.max_resource_size,
            )?;
            let mut data = read_mip(bytes, &texture, level)?;
            let cube = data.len() / cubes;
            data.truncate(cube * (usize::from(layer) + 1));
            Ok(data.split_off(cube * usize::from(layer)))
        })
        .collect::<Result<_>>()?;
    let radiance = texture.radiance.and_then(|(start, count)| {
        let first = usize::from(layer) * 27;
        (first + 27 <= count).then(|| {
            std::array::from_fn(|index| {
                let at = start + (first + index) * 4;
                f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
            })
        })
    });
    Ok(VtexCube {
        format,
        source_size: u32::from(texture.width),
        size: edge(base),
        levels,
        radiance,
    })
}

/// All slices of the largest level of a volume texture, such as a light probe
/// atlas. One that takes more than `max_bytes` is refused before it is
/// unpacked.
pub(crate) fn read_vtex_volume(bytes: &[u8], max_bytes: usize) -> Result<VtexBlocks> {
    read_light_blocks(bytes, Shape::Volume, max_bytes, |_| Ok(0))
}

/// The level `choose` picks, read no further than its end.
fn read_light_blocks(
    mut source: impl TextureBytes,
    shape: Shape,
    max_level_bytes: usize,
    choose: impl Fn(&TextureMetadata) -> Result<u8>,
) -> Result<VtexBlocks> {
    let limits = VtexDecodeLimits::default();
    let (_, texture) = open_texture(&mut source, limits, shape)?;
    let format = match texture.format {
        VtexFormat::Bc6h => VtexBlockFormat::Bc6h,
        VtexFormat::Bc7 => VtexBlockFormat::Bc7,
        VtexFormat::Ati2n => VtexBlockFormat::Bc5,
        VtexFormat::Ati1n => VtexBlockFormat::Bc4,
        other => return Err(other.unsupported()),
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
    validate_payload_length(source.total(), &texture)?;
    let level = choose(&texture)?;
    enforce_limit(
        "light texture level",
        level_bytes(&texture, level)?,
        limits.max_resource_size.min(max_level_bytes),
    )?;
    let (width, height) = level_size(&texture, level);
    let bytes = source.prefix(levels_end(&texture, level)?)?;
    Ok(VtexBlocks {
        format,
        width,
        height,
        depth: level_depth(&texture, level),
        data: read_mip(bytes, &texture, level)?,
    })
}
