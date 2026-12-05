//! Material textures as mip chains a browser uploads: colour and mask blocks
//! handed on where WebGL takes them, other colour as RGBA, other masks as one
//! or two bytes per texel.
use super::{
    FLAG_YCOCG_DXT5, Shape, TextureBytes, TextureMetadata, VtexDecodeLimits, VtexFormat,
    decode_pixels, invalid_texture, level_size, levels_end, open_texture, read_mip,
    validate_payload_length, validate_texture_shape,
};
use crate::{Kv3Value, Resource, Result, SourceAssetError, decode_kv3};

/// Pixel layout of the levels of a [`VtexMipChain`]. Whether colour is sRGB
/// encoded is not stored in the texture: it follows from the material
/// parameter that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtexEncoding {
    /// 4x4 blocks of 8 bytes, RGB without alpha (`RGB_S3TC_DXT1`).
    Bc1,
    /// 4x4 blocks of 16 bytes.
    Bc3,
    /// 4x4 blocks of 16 bytes.
    Bc7,
    /// Four bytes per pixel, row major.
    Rgba8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VtexMip {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Stored levels of a texture from a chosen size downwards.
#[derive(Debug, Clone, PartialEq)]
pub struct VtexMipChain {
    pub encoding: VtexEncoding,
    /// Largest first, each half the size of the one before. Compiled chains
    /// usually stop at 4x4, so a renderer must not sample beyond the last.
    pub mips: Vec<VtexMip>,
    /// The level of the full texture that `mips[0]` is: how many larger
    /// levels were left out.
    pub first_level: u8,
    /// The linear average colour of the texture, which material colour
    /// adjustments pivot on.
    pub reflectivity: [f32; 3],
}

#[cfg(test)]
impl VtexMipChain {
    /// Pixels of one level, to inspect what compressed blocks hold.
    pub(crate) fn rgba8(&self, level: usize) -> Result<Vec<u8>> {
        let mip = self
            .mips
            .get(level)
            .ok_or_else(|| invalid_texture(0, format!("there is no mip level {level}")))?;
        let format = match self.encoding {
            VtexEncoding::Bc1 => VtexFormat::Dxt1,
            VtexEncoding::Bc3 => VtexFormat::Dxt5,
            VtexEncoding::Bc7 => VtexFormat::Bc7,
            VtexEncoding::Rgba8 => return Ok(mip.data.clone()),
        };
        decode_material_pixels(format, mip.width as usize, mip.height as usize, &mip.data)
    }
}

/// The stored mips of a material texture whose larger edge is at most
/// `max_edge`. BC1, BC3 and BC7 blocks are handed through untouched when every
/// level has a size browsers accept; everything else becomes RGBA.
///
/// Unlike the radar decoder this keeps the stored size even when the display
/// rectangle is 1x1, because texture coordinates span the stored texture.
/// Sprite sheets are refused: drawn whole they would show every frame at once.
pub(crate) fn decode_vtex_mip_chain(
    source: impl TextureBytes,
    max_edge: u32,
) -> Result<VtexMipChain> {
    colour_chain(source, max_edge, Sheets::Refused)
}

/// [`decode_vtex_mip_chain`] for the atlas of a material that steps through it
/// on its own grid, which may carry a sprite sheet. The sheet is not read.
pub(crate) fn decode_vtex_atlas_chain(
    source: impl TextureBytes,
    max_edge: u32,
) -> Result<VtexMipChain> {
    colour_chain(source, max_edge, Sheets::Whole)
}

/// Whether a texture with a sprite sheet may be read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sheets {
    Refused,
    Whole,
}

fn colour_chain(
    mut source: impl TextureBytes,
    max_edge: u32,
    sheets: Sheets,
) -> Result<VtexMipChain> {
    let (texture, base) = open_material_texture(&mut source, max_edge, sheets, |format| {
        matches!(
            format,
            VtexFormat::Dxt1
                | VtexFormat::Dxt5
                | VtexFormat::I8
                | VtexFormat::Rgba8888
                | VtexFormat::Bc7
                | VtexFormat::Ia88
                | VtexFormat::Bgra8888
        )
    })?;

    let uploadable = uploadable(&texture, base);
    let bytes = source.prefix(levels_end(&texture, base)?)?;
    let encoding = match texture.format {
        VtexFormat::Dxt1 if uploadable => VtexEncoding::Bc1,
        VtexFormat::Dxt5 if uploadable => VtexEncoding::Bc3,
        VtexFormat::Bc7 if uploadable => VtexEncoding::Bc7,
        _ => VtexEncoding::Rgba8,
    };
    let mips = (base..texture.mip_levels)
        .map(|level| {
            let (width, height) = level_size(&texture, level);
            let stored = read_mip(bytes, &texture, level)?;
            let data = if encoding == VtexEncoding::Rgba8 {
                decode_material_pixels(texture.format, width as usize, height as usize, &stored)?
            } else {
                stored
            };
            Ok(VtexMip {
                width,
                height,
                data,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(VtexMipChain {
        encoding,
        mips,
        first_level: base,
        reflectivity: texture.reflectivity,
    })
}

/// How the levels of a [`VtexMaskChain`] are laid out. The values are linear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtexMaskEncoding {
    /// One channel in 4x4 blocks of 8 bytes (`ATI1N`), handed on as stored.
    Bc4,
    /// Two channels in 4x4 blocks of 16 bytes (`ATI2N`), handed on as stored.
    Bc5,
    /// One byte per texel: `ATI1N` levels that are not whole blocks.
    R8,
    /// Two bytes per texel, red then green: `ATI2N` levels that are not
    /// whole blocks.
    Rg8,
}

/// Stored levels of a mask from a chosen size downwards, largest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VtexMaskChain {
    pub encoding: VtexMaskEncoding,
    pub mips: Vec<VtexMip>,
}

/// The stored levels of a mask (`ATI1N` with one channel or `ATI2N` with two,
/// as shaders' tint and blend masks are compiled) whose larger edge is at most
/// `max_edge`. The blocks are handed on untouched when every level has a size
/// browsers accept, as colour blocks are; otherwise they become one or two
/// bytes per texel.
pub(crate) fn decode_vtex_mask_chain(
    mut source: impl TextureBytes,
    max_edge: u32,
) -> Result<VtexMaskChain> {
    let (texture, base) =
        open_material_texture(&mut source, max_edge, Sheets::Refused, |format| {
            matches!(format, VtexFormat::Ati1n | VtexFormat::Ati2n)
        })?;
    let bytes = source.prefix(levels_end(&texture, base)?)?;
    let two = texture.format == VtexFormat::Ati2n;
    let encoding = match (uploadable(&texture, base), two) {
        (true, false) => VtexMaskEncoding::Bc4,
        (true, true) => VtexMaskEncoding::Bc5,
        (false, false) => VtexMaskEncoding::R8,
        (false, true) => VtexMaskEncoding::Rg8,
    };
    let mips = (base..texture.mip_levels)
        .map(|level| {
            let (width, height) = level_size(&texture, level);
            let stored = read_mip(bytes, &texture, level)?;
            let data = match encoding {
                VtexMaskEncoding::Bc4 | VtexMaskEncoding::Bc5 => stored,
                VtexMaskEncoding::R8 | VtexMaskEncoding::Rg8 => {
                    let (width, height) = (width as usize, height as usize);
                    let mut texels = vec![0_u32; width * height];
                    let decoded = if two {
                        texture2ddecoder::decode_bc5(&stored, width, height, &mut texels)
                    } else {
                        texture2ddecoder::decode_bc4(&stored, width, height, &mut texels)
                    };
                    decoded.map_err(|message| {
                        SourceAssetError::TextureDecompression(message.to_owned())
                    })?;
                    // The decoder writes BGRA words: red is byte 2, green 1.
                    let channels: &[usize] = if two { &[2, 1] } else { &[2] };
                    texels
                        .into_iter()
                        .flat_map(|pixel| channels.iter().map(move |&at| pixel.to_le_bytes()[at]))
                        .collect()
                }
            };
            Ok(VtexMip {
                width,
                height,
                data,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(VtexMaskChain { encoding, mips })
}

/// WebGL takes a compressed level only when each edge is a whole number of
/// blocks, or below a block for a level other than the first.
fn uploadable(texture: &TextureMetadata, base: u8) -> bool {
    (base..texture.mip_levels).all(|level| {
        let whole = |edge: u32| edge.is_multiple_of(4) || (level > base && edge < 4);
        let (width, height) = level_size(texture, level);
        whole(width) && whole(height)
    })
}

/// The checked header of a material texture, and the first level within
/// `max_edge`.
fn open_material_texture(
    source: &mut impl TextureBytes,
    max_edge: u32,
    sheets: Sheets,
    readable: impl Fn(VtexFormat) -> bool,
) -> Result<(TextureMetadata, u8)> {
    let limits = VtexDecodeLimits::default();
    let total = source.total();
    let (resource, texture) = open_texture(source, limits, Shape::Flat)?;
    validate_texture_shape(&texture, limits)?;
    if !readable(texture.format) {
        return Err(texture.format.unsupported());
    }
    validate_material_texture(total, &resource, &texture, sheets)?;

    let edge = |level: u8| {
        let (width, height) = level_size(&texture, level);
        width.max(height)
    };
    let base = (0..texture.mip_levels)
        .find(|level| edge(*level) <= max_edge)
        .ok_or_else(|| SourceAssetError::LimitExceeded {
            kind: "smallest stored texture mip edge",
            actual: u64::from(edge(texture.mip_levels - 1)),
            limit: u64::from(max_edge),
        })?;
    Ok((texture, base))
}

/// Refuses every texture whose stored texels are not what a sampler would read,
/// so that none is drawn wrongly without notice.
fn validate_material_texture(
    total: usize,
    resource: &Resource<'_>,
    texture: &TextureMetadata,
    sheets: Sheets,
) -> Result<()> {
    let unsupported = |message: String| Err(invalid_texture(texture.payload_offset, message));
    if texture.flags & FLAG_YCOCG_DXT5 != 0 {
        return unsupported("YCoCg encoded colour is not supported".to_owned());
    }
    if texture.sprite_sheet && sheets == Sheets::Refused {
        return unsupported("sprite sheet textures are not supported".to_owned());
    }
    // A display rectangle of 1x1 marks a constant or leaves the image whole;
    // any other smaller one would mean the stored edges are padding.
    let display = (texture.actual_width, texture.actual_height);
    if display != (texture.width, texture.height) && display != (1, 1) {
        return unsupported(format!(
            "padded texture with a {}x{} display rectangle is not supported",
            display.0, display.1
        ));
    }
    if let Some(block) = resource.unique(*b"RED2")?
        && let Some(step) = colour_conversion(&decode_kv3(block.data)?)?
    {
        return unsupported(format!("compiler step {step:?} is not supported"));
    }

    validate_payload_length(total, texture)
}

/// The compiler records encodings that a shader has to undo only in the edit
/// information.
pub(super) fn colour_conversion(edit_info: &Kv3Value) -> Result<Option<&str>> {
    let Some(dependencies) = edit_info.get("m_SpecialDependencies") else {
        return Ok(None);
    };
    for dependency in dependencies.array()? {
        let step = dependency.field("m_String")?.string()?;
        if step.contains("YCoCg") || step.contains("HemiOct") {
            return Ok(Some(step));
        }
    }
    Ok(None)
}

/// BC1 is colour only in these textures, whatever its blocks select.
fn decode_material_pixels(
    format: VtexFormat,
    width: usize,
    height: usize,
    stored: &[u8],
) -> Result<Vec<u8>> {
    let mut rgba = decode_pixels(format, width, height, stored)?;
    if format == VtexFormat::Dxt1 {
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
    }
    Ok(rgba)
}
