use std::{borrow::Cow, ops::Range};

use crate::{Kv3Value, Resource, Result, SourceAssetError, VpkArchive, decode_kv3};

const EXTRA_ENTRY_LENGTH: usize = 12;
const TEXTURE_HEADER_LENGTH: usize = 40;
const FLAG_CUBE_TEXTURE: u16 = 1 << 4;
const FLAG_VOLUME_TEXTURE: u16 = 1 << 5;
const FLAG_TEXTURE_ARRAY: u16 = 1 << 6;
const FLAG_YCOCG_DXT5: u16 = 1 << 8;
const EXTRA_SPRITE_SHEET: u32 = 2;
const EXTRA_METADATA: u32 = 3;
const EXTRA_COMPRESSED_MIP_SIZE: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VtexDecodeLimits {
    pub max_resource_size: usize,
    pub max_blocks: usize,
    pub max_extra_entries: usize,
    pub max_mip_levels: u8,
    pub max_dimension: u16,
    pub max_pixels: usize,
    pub max_decoded_bytes: usize,
    pub max_encoded_bytes: usize,
}

impl Default for VtexDecodeLimits {
    fn default() -> Self {
        Self {
            max_resource_size: 256 * 1024 * 1024,
            max_blocks: 64,
            max_extra_entries: 64,
            max_mip_levels: 16,
            max_dimension: 8_192,
            max_pixels: 4_096 * 4_096,
            max_decoded_bytes: 64 * 1024 * 1024,
            max_encoded_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedVtexImage {
    pub width: u32,
    pub height: u32,
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
}

/// How the images of a texture are arranged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// One two-dimensional image.
    Flat,
    /// A two-dimensional image, possibly stored as an array of one layer.
    OneLayer,
    /// Slices of a volume, which halve with each level like the other edges.
    Volume,
    /// Six square faces, +X -X +Y -Y +Z -Z.
    Cube,
}

#[derive(Debug)]
struct TextureMetadata {
    flags: u16,
    /// Linear average colour, as the compiler measured it.
    reflectivity: [f32; 3],
    width: u16,
    height: u16,
    /// One unless the texture is a volume.
    depth: u16,
    actual_width: u16,
    actual_height: u16,
    format: u8,
    mip_levels: u8,
    compressed_mips: Option<Vec<usize>>,
    compressed: bool,
    sprite_sheet: Option<Range<usize>>,
    payload_offset: usize,
}

/// Pixel layout of the levels of a [`VtexMipChain`]. Whether colour is sRGB
/// encoded is not stored in the texture: it follows from the material
/// parameter that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtexEncoding {
    /// Two independent linear channels in 4x4 RGTC blocks.
    Bc5,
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
            VtexEncoding::Bc1 => 1,
            VtexEncoding::Bc5 => 21,
            VtexEncoding::Bc3 => 2,
            VtexEncoding::Bc7 => 20,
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
pub fn decode_vtex_mip_chain(bytes: &[u8], max_edge: u32) -> Result<VtexMipChain> {
    material_chain(
        bytes,
        bytes.len(),
        whole(bytes),
        max_edge,
        TextureUse::Colour,
        false,
    )
}

/// [`decode_vtex_mip_chain`] for the atlas of a material that steps through it
/// on its own grid, which may carry a sprite sheet. The sheet is not read.
pub(crate) fn decode_vtex_atlas_chain(bytes: &[u8], max_edge: u32) -> Result<VtexMipChain> {
    material_chain(
        bytes,
        bytes.len(),
        whole(bytes),
        max_edge,
        TextureUse::Atlas,
        false,
    )
}

/// A mask or packed set of linear material channels. Unlike base colour,
/// authored mips too large for the preview can be box-filtered in byte space.
pub(crate) fn decode_vtex_linear_chain(bytes: &[u8], max_edge: u32) -> Result<VtexMipChain> {
    material_chain(
        bytes,
        bytes.len(),
        whole(bytes),
        max_edge,
        TextureUse::LinearData,
        false,
    )
}

/// VSKM preserves RGTC blocks for both the `HemiOct` normal and linear R/G
/// roughness/metalness pair. The two slots accept different compiler steps.
pub(crate) fn decode_model_rg(
    bytes: &[u8],
    max_edge: u32,
    usage: TextureUse,
) -> Result<VtexMipChain> {
    material_chain(bytes, bytes.len(), whole(bytes), max_edge, usage, true)
}

/// The sampler semantics determine which compiler conversions are meaningful.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextureUse {
    Colour,
    Atlas,
    /// The authored RG hemi-octahedral normal and its linear B roughness, kept
    /// so the GPU filters the encoded channels before decoding the normal.
    NormalRoughness,
    LinearData,
}

/// The material chain of a texture of `length` bytes that starts with `head`,
/// which holds at least its resource blocks. The payload stores the smallest
/// level first, so `read` is asked at most once, for the start of the texture
/// up to the largest level kept, and larger levels are never read.
pub(crate) fn material_chain(
    head: &[u8],
    length: usize,
    read: impl FnOnce(Range<usize>) -> Result<Vec<u8>>,
    max_edge: u32,
    usage: TextureUse,
    keep_bc5: bool,
) -> Result<VtexMipChain> {
    let (texture, base) = open_material_texture(head, length, max_edge, usage, |format| {
        matches!(format, 1..=4 | 20 | 22 | 28)
            || (format == 21 && (usage == TextureUse::NormalRoughness || keep_bc5))
    })?;
    let bytes = texture_prefix(head, mip_range(&texture, base)?.end, read)?;
    let bytes = bytes.as_ref();

    let (width, height) = level_size(&texture, base);
    if width.max(height) > max_edge {
        let stored = read_mip(bytes, &texture, base)?;
        let data =
            decode_material_pixels(texture.format, width as usize, height as usize, &stored)?;
        return Ok(VtexMipChain {
            encoding: VtexEncoding::Rgba8,
            mips: filtered_levels::<4>(
                &VtexMip {
                    width,
                    height,
                    data,
                },
                max_edge,
            ),
            reflectivity: texture.reflectivity,
        });
    }

    // WebGL takes a compressed level only when each edge is a whole number of
    // blocks, or below a block for a level other than the first.
    let uploadable = (base..texture.mip_levels).all(|level| {
        let whole = |edge: u32| edge.is_multiple_of(4) || (level > base && edge < 4);
        let (width, height) = level_size(&texture, level);
        whole(width) && whole(height)
    });
    let encoding = match texture.format {
        1 if uploadable => VtexEncoding::Bc1,
        2 if uploadable => VtexEncoding::Bc3,
        20 if uploadable => VtexEncoding::Bc7,
        21 if uploadable && keep_bc5 => VtexEncoding::Bc5,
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
        reflectivity: texture.reflectivity,
    })
}

/// The stored levels of a single-channel mask (`ATI1N`, as shaders' tint masks
/// are compiled) whose larger edge is at most `max_edge`, one byte per texel.
/// The values are linear.
pub fn decode_vtex_mask_chain(bytes: &[u8], max_edge: u32) -> Result<Vec<VtexMip>> {
    mask_chain(bytes, bytes.len(), whole(bytes), max_edge)
}

/// [`decode_vtex_mask_chain`] read as [`material_chain`] is.
pub(crate) fn mask_chain(
    head: &[u8],
    length: usize,
    read: impl FnOnce(Range<usize>) -> Result<Vec<u8>>,
    max_edge: u32,
) -> Result<Vec<VtexMip>> {
    let (texture, base) =
        open_material_texture(head, length, max_edge, TextureUse::LinearData, |format| {
            format == 27
        })?;
    let bytes = texture_prefix(head, mip_range(&texture, base)?.end, read)?;
    let bytes = bytes.as_ref();
    let read = |level| {
        let (width, height) = level_size(&texture, level);
        let stored = read_mip(bytes, &texture, level)?;
        let mut texels = vec![0_u32; width as usize * height as usize];
        texture2ddecoder::decode_bc4(&stored, width as usize, height as usize, &mut texels)
            .map_err(|message| SourceAssetError::TextureDecompression(message.to_owned()))?;
        Ok(VtexMip {
            width,
            height,
            // The decoder writes BGRA words and puts the value in red.
            data: texels
                .into_iter()
                .map(|pixel| pixel.to_le_bytes()[2])
                .collect(),
        })
    };
    let (width, height) = level_size(&texture, base);
    if width.max(height) > max_edge {
        return Ok(filtered_levels::<1>(&read(base)?, max_edge));
    }
    (base..texture.mip_levels).map(read).collect()
}

/// Some CS2 maps ship only a large mip of a linear texture. Build the
/// preview chain from the smallest authored mip, averaging encoded channels
/// just as sampling the linear normal/roughness and mask textures does.
fn filtered_levels<const CHANNELS: usize>(source: &VtexMip, max_edge: u32) -> Vec<VtexMip> {
    let top = bounded_level::<CHANNELS>(source, max_edge);
    let (mut width, mut height) = (top.width, top.height);
    let mut levels = vec![top];
    while width > 1 || height > 1 {
        width = (width / 2).max(1);
        height = (height / 2).max(1);
        let previous = &levels[levels.len() - 1];
        levels.push(box_filter::<CHANNELS>(previous, width, height));
    }
    levels
}

fn bounded_level<const CHANNELS: usize>(source: &VtexMip, max_edge: u32) -> VtexMip {
    let mut width = source.width;
    let mut height = source.height;
    while width.max(height) > max_edge {
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }
    box_filter::<CHANNELS>(source, width, height)
}

fn box_filter<const CHANNELS: usize>(source: &VtexMip, width: u32, height: u32) -> VtexMip {
    let mut data = Vec::with_capacity(width as usize * height as usize * CHANNELS);
    for y in 0..height {
        let top = y * source.height / height;
        let bottom = (y + 1) * source.height / height;
        for x in 0..width {
            let left = x * source.width / width;
            let right = (x + 1) * source.width / width;
            let count = (right - left) * (bottom - top);
            let mut sums = [0u32; CHANNELS];
            for row in top..bottom {
                let start = ((row * source.width + left) as usize) * CHANNELS;
                let end = ((row * source.width + right) as usize) * CHANNELS;
                for pixel in source.data[start..end].as_chunks::<CHANNELS>().0 {
                    for (sum, &value) in sums.iter_mut().zip(pixel) {
                        *sum += u32::from(value);
                    }
                }
            }
            data.extend(sums.map(|sum| u8::try_from((sum + count / 2) / count).unwrap()));
        }
    }
    VtexMip {
        width,
        height,
        data,
    }
}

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
/// Larger levels are not unpacked: shipped lightmaps declare 8192 texels a
/// side.
pub(crate) fn read_vtex_lightmap(bytes: &[u8], max_edge: u32) -> Result<VtexBlocks> {
    lightmap_level(bytes, bytes.len(), whole(bytes), max_edge)
}

/// [`read_vtex_lightmap`] read as [`material_chain`] is.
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

/// The levels of a sky cube, their blocks as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VtexCube {
    /// Face edge of the first level.
    pub(crate) size: u32,
    /// Largest first; each holds its six unsigned BC6H faces, +X -X +Y -Y +Z
    /// -Z.
    pub(crate) levels: Vec<Vec<u8>>,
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
            read_mip(bytes, &texture, level)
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
        return Ok((dimensions, level));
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
        data: read_mip(&bytes, &texture, level)?,
    })
}

/// One stored level of a two-dimensional texture, its texels as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VtexLevel {
    /// The compiled format code, such as 20 for BC7 or 10 for RGBA16F.
    pub(crate) format: u8,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data: Vec<u8>,
}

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

/// Read the frame table and one GPU-ready level. Large particle atlases ship only a
/// few mips, and copying their full-resolution payload would dominate cold extraction.
pub(crate) fn read_vtex_archive_sprite(
    archive: &VpkArchive,
    path: &str,
    max_edge: u32,
) -> Result<(Vec<u8>, VtexLevel)> {
    let (entry, prefix, length) = archive_texture_header(archive, path)?;
    let limits = VtexDecodeLimits::default();
    let data = parse_resource(&prefix, limits)?;
    let texture = parse_texture_metadata(&prefix, data, limits, Shape::Flat)?;
    validate_texture_shape(&texture, limits)?;
    validate_material_texture(&prefix, &texture, TextureUse::Atlas, length)?;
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
    let pixels = unpack_mip(&stored, &texture, level, range.start)?;
    let mip = match texture.format {
        format @ (2 | 19) if width.max(height) <= max_edge => VtexLevel {
            format,
            width,
            height,
            data: pixels,
        },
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
            VtexLevel {
                format: 4,
                width: mip.width,
                height: mip.height,
                data: mip.data,
            }
        }
        format => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(format)),
    };
    Ok((prefix[sheet.clone()].to_vec(), mip))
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

/// The reader of a texture that is at hand whole.
fn whole(bytes: &[u8]) -> impl FnOnce(Range<usize>) -> Result<Vec<u8>> + '_ {
    |range| Ok(require_range(bytes, range.start, range.len())?.to_vec())
}

/// The first `end` bytes of a texture that starts with `head`. They are read
/// from the start, so a package checks a texture used whole against its CRC.
fn texture_prefix(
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
        data: unpack_mip(&stored, &texture, level, range.start)?,
    })
}

/// The checked header and the first level within the budget, or the smallest
/// authored mip for linear formats that we can filter accurately.
fn open_material_texture(
    head: &[u8],
    length: usize,
    max_edge: u32,
    usage: TextureUse,
    readable: impl Fn(u8) -> bool,
) -> Result<(TextureMetadata, u8)> {
    let limits = VtexDecodeLimits::default();
    enforce_limit("compiled texture input", length, limits.max_resource_size)?;
    let data = parse_resource(head, limits)?;
    let texture = parse_texture_metadata(head, data, limits, Shape::Flat)?;
    validate_texture_shape(&texture, limits)?;
    if !readable(texture.format) {
        return Err(SourceAssetError::UnsupportedCompiledTextureFormat(
            texture.format,
        ));
    }
    validate_material_texture(head, &texture, usage, length)?;

    let edge = |level: u8| {
        let (width, height) = level_size(&texture, level);
        width.max(height)
    };
    let base = (0..texture.mip_levels)
        .find(|level| edge(*level) <= max_edge)
        .or_else(|| {
            (max_edge > 0 && matches!(usage, TextureUse::NormalRoughness | TextureUse::LinearData))
                .then_some(texture.mip_levels - 1)
        })
        .ok_or_else(|| SourceAssetError::LimitExceeded {
            kind: "smallest stored texture mip edge",
            actual: u64::from(edge(texture.mip_levels - 1)),
            limit: u64::from(max_edge),
        })?;
    Ok((texture, base))
}

fn level_size(texture: &TextureMetadata, level: u8) -> (u32, u32) {
    (
        u32::from((texture.width >> level).max(1)),
        u32::from((texture.height >> level).max(1)),
    )
}

/// Images that follow each other in one level: the slices of a volume or the
/// faces of a cube.
fn level_depth(texture: &TextureMetadata, level: u8) -> u32 {
    if texture.flags & FLAG_CUBE_TEXTURE != 0 {
        return 6;
    }
    u32::from((texture.depth >> level).max(1))
}

/// Unpacked bytes of one level, all its slices together.
fn level_bytes(texture: &TextureMetadata, level: u8) -> Result<usize> {
    checked_mul(
        mip_size(texture.format, texture.width, texture.height, level)?,
        level_depth(texture, level) as usize,
        "mip slices",
    )
}

/// The payload holds exactly the declared levels, smallest first.
fn validate_payload_length(length: usize, texture: &TextureMetadata) -> Result<()> {
    let mut payload = 0;
    for level in 0..texture.mip_levels {
        payload = checked_add(payload, stored_mip_size(texture, level)?, "mip payload")?;
    }
    let actual = length
        .checked_sub(texture.payload_offset)
        .ok_or_else(|| invalid_texture(texture.payload_offset, "texture payload exceeds input"))?;
    if actual != payload {
        return Err(invalid_texture(
            texture.payload_offset,
            format!(
                "payload of {actual} bytes does not match the {payload} bytes of its mip levels"
            ),
        ));
    }
    Ok(())
}

/// Refuses every texture whose stored texels are not what a sampler would read,
/// so that none is drawn wrongly without notice.
fn validate_material_texture(
    bytes: &[u8],
    texture: &TextureMetadata,
    usage: TextureUse,
    payload_length: usize,
) -> Result<()> {
    let unsupported = |message: String| Err(invalid_texture(texture.payload_offset, message));
    if texture.flags & FLAG_YCOCG_DXT5 != 0 {
        return unsupported("YCoCg encoded colour is not supported".to_owned());
    }
    if texture.sprite_sheet.is_some() && usage != TextureUse::Atlas {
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
    if let Some(block) = Resource::parse(bytes)?.unique(*b"RED2")?
        && let Some(step) = colour_conversion(&decode_kv3(block.data)?, usage)?
    {
        return unsupported(format!("compiler step {step:?} is not supported"));
    }

    validate_payload_length(payload_length, texture)
}

/// The compiler records encodings that a shader has to undo only in the edit
/// information.
fn colour_conversion(edit_info: &Kv3Value, usage: TextureUse) -> Result<Option<&str>> {
    let Some(dependencies) = edit_info.get("m_SpecialDependencies") else {
        return Ok(None);
    };
    for dependency in dependencies.array()? {
        let step = dependency.field("m_String")?.string()?;
        if step.contains("YCoCg")
            || (step.contains("HemiOct") && usage != TextureUse::NormalRoughness)
        {
            return Ok(Some(step));
        }
    }
    Ok(None)
}

/// BC1 is colour only in these textures, whatever its blocks select.
fn decode_material_pixels(
    format: u8,
    width: usize,
    height: usize,
    stored: &[u8],
) -> Result<Vec<u8>> {
    let mut rgba = decode_pixels(format, width, height, stored)?;
    if format == 1 {
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
    }
    Ok(rgba)
}

#[derive(Debug, Clone, Copy)]
struct DataBlock {
    offset: usize,
    end: usize,
}

pub fn decode_vtex_to_browser_image(bytes: &[u8]) -> Result<DecodedVtexImage> {
    decode_vtex_to_browser_image_with_limits(bytes, VtexDecodeLimits::default())
}

pub fn decode_vtex_to_browser_image_with_limits(
    bytes: &[u8],
    limits: VtexDecodeLimits,
) -> Result<DecodedVtexImage> {
    enforce_limit(
        "compiled texture input",
        bytes.len(),
        limits.max_resource_size,
    )?;
    let data = parse_resource(bytes, limits)?;
    let texture = parse_texture_metadata(bytes, data, limits, Shape::Flat)?;
    validate_texture_shape(&texture, limits)?;

    if matches!(texture.format, 15..=18 | 29 | 30) {
        return decode_embedded_image(bytes, &texture, limits);
    }
    if texture.flags & FLAG_YCOCG_DXT5 != 0 {
        return Err(SourceAssetError::UnsupportedCompiledTextureFormat(
            texture.format,
        ));
    }

    let mip = read_mip(bytes, &texture, 0)?;
    let rgba = decode_pixels(
        texture.format,
        usize::from(texture.width),
        usize::from(texture.height),
        &mip,
    )?;
    let rgba = crop_rgba(
        &rgba,
        usize::from(texture.width),
        usize::from(texture.actual_width),
        usize::from(texture.actual_height),
    )?;
    let png = encode_png(texture.actual_width, texture.actual_height, &rgba, limits)?;
    Ok(DecodedVtexImage {
        width: u32::from(texture.actual_width),
        height: u32::from(texture.actual_height),
        mime_type: "image/png",
        bytes: png,
    })
}

fn parse_resource(bytes: &[u8], limits: VtexDecodeLimits) -> Result<DataBlock> {
    // Container faults are reported as texture faults, which callers expect.
    let resource = Resource::parse_with_block_limit(bytes, limits.max_blocks)
        .and_then(|resource| Ok((resource.required(*b"DATA")?, resource.declared_size())));
    let (data, declared_size) = resource.map_err(|error| match error {
        SourceAssetError::InvalidResource { offset, message } => invalid_texture(offset, message),
        other => other,
    })?;
    let data = DataBlock {
        offset: data.offset,
        end: data.offset + data.data.len(),
    };
    if data.end != declared_size {
        return Err(invalid_texture(
            data.end,
            "texture payload does not immediately follow the DATA block",
        ));
    }
    Ok(data)
}

fn parse_texture_metadata(
    bytes: &[u8],
    data: DataBlock,
    limits: VtexDecodeLimits,
    shape: Shape,
) -> Result<TextureMetadata> {
    require_range_with_end(bytes, data.offset, TEXTURE_HEADER_LENGTH, data.end)?;
    if read_u16(bytes, data.offset)? != 1 {
        return Err(invalid_texture(
            data.offset,
            "unsupported texture metadata version",
        ));
    }
    let flags = read_u16(bytes, data.offset + 2)?;
    let mut reflectivity = [0.0; 3];
    for (channel, value) in reflectivity.iter_mut().enumerate() {
        let stored = f32::from_bits(read_u32(bytes, data.offset + 4 + channel * 4)?);
        // Only colour adjustments read it, so a junk value just pivots on black.
        *value = if stored.is_finite() { stored } else { 0.0 };
    }
    let arrangement = flags & (FLAG_CUBE_TEXTURE | FLAG_VOLUME_TEXTURE | FLAG_TEXTURE_ARRAY);
    let (fits, expected) = match shape {
        Shape::Flat => (
            arrangement == 0,
            "only two-dimensional textures are supported",
        ),
        Shape::OneLayer => (
            arrangement == 0 || arrangement == FLAG_TEXTURE_ARRAY,
            "expected a two-dimensional texture or an array",
        ),
        Shape::Volume => (
            arrangement == FLAG_VOLUME_TEXTURE,
            "expected a volume texture",
        ),
        Shape::Cube => (arrangement == FLAG_CUBE_TEXTURE, "expected a cube texture"),
    };
    if !fits {
        return Err(invalid_texture(data.offset + 2, expected));
    }
    let width = read_u16(bytes, data.offset + 20)?;
    let height = read_u16(bytes, data.offset + 22)?;
    let depth = read_u16(bytes, data.offset + 24)?;
    if shape != Shape::Volume && depth != 1 {
        return Err(invalid_texture(
            data.offset + 24,
            format!("expected texture depth 1, got {depth}"),
        ));
    }
    let format = read_u8(bytes, data.offset + 26)?;
    let mip_levels = read_u8(bytes, data.offset + 27)?;
    if mip_levels == 0 || mip_levels > limits.max_mip_levels {
        return Err(invalid_texture(
            data.offset + 27,
            format!("invalid mip level count {mip_levels}"),
        ));
    }

    let extra_offset = usize_from_u32(read_u32(bytes, data.offset + 32)?, data.offset + 32)?;
    let extra_count = usize_from_u32(read_u32(bytes, data.offset + 36)?, data.offset + 36)?;
    enforce_limit(
        "compiled texture extra-data entry count",
        extra_count,
        limits.max_extra_entries,
    )?;
    let mut actual_width = width;
    let mut actual_height = height;
    let mut compressed_mips = None;
    let mut compressed = false;
    let mut sprite_sheet = None;

    if extra_count > 0 {
        if extra_offset < 8 {
            return Err(invalid_texture(
                data.offset + 32,
                "extra-data relative offset is smaller than its base",
            ));
        }
        let current = checked_add(data.offset, TEXTURE_HEADER_LENGTH, "texture header end")?;
        let table = checked_add(current, extra_offset - 8, "extra-data table offset")?;
        let table_length = checked_mul(extra_count, EXTRA_ENTRY_LENGTH, "extra-data table length")?;
        require_range_with_end(bytes, table, table_length, data.end)?;

        for index in 0..extra_count {
            let entry = checked_add(
                table,
                checked_mul(index, EXTRA_ENTRY_LENGTH, "extra-data entry offset")?,
                "extra-data entry offset",
            )?;
            let kind = read_u32(bytes, entry)?;
            let relative_field = entry + 4;
            let relative = usize_from_u32(read_u32(bytes, relative_field)?, relative_field)?;
            let payload = checked_add(relative_field, relative, "extra-data payload offset")?;
            let size = usize_from_u32(read_u32(bytes, entry + 8)?, entry + 8)?;
            require_range_with_end(bytes, payload, size, data.end)?;

            match kind {
                EXTRA_SPRITE_SHEET => {
                    if sprite_sheet.replace(payload..payload + size).is_some() {
                        return Err(invalid_texture(entry, "duplicate sprite sheet"));
                    }
                }
                EXTRA_METADATA if size >= 6 => {
                    let candidate_width = read_u16(bytes, payload + 2)?;
                    let candidate_height = read_u16(bytes, payload + 4)?;
                    if candidate_width > 0
                        && candidate_height > 0
                        && candidate_width <= width
                        && candidate_height <= height
                    {
                        actual_width = candidate_width;
                        actual_height = candidate_height;
                    }
                }
                EXTRA_COMPRESSED_MIP_SIZE => {
                    if compressed_mips.is_some() {
                        return Err(invalid_texture(entry, "duplicate compressed-mip metadata"));
                    }
                    require_range_with_end(bytes, payload, 12, data.end)?;
                    let compression_flag = read_u32(bytes, payload)?;
                    if compression_flag > 1 {
                        return Err(invalid_texture(
                            payload,
                            format!("invalid compressed-mip flag {compression_flag}"),
                        ));
                    }
                    let sizes_relative =
                        usize_from_u32(read_u32(bytes, payload + 4)?, payload + 4)?;
                    let count = usize_from_u32(read_u32(bytes, payload + 8)?, payload + 8)?;
                    if count != usize::from(mip_levels) {
                        return Err(invalid_texture(
                            payload + 8,
                            format!(
                                "compressed-mip count {count} does not match {mip_levels} levels"
                            ),
                        ));
                    }
                    let sizes_start =
                        checked_add(payload + 4, sizes_relative, "compressed-mip size offset")?;
                    let sizes_length = checked_mul(count, 4, "compressed-mip size table")?;
                    require_range_with_end(bytes, sizes_start, sizes_length, data.end)?;
                    let mut sizes = Vec::with_capacity(count);
                    for mip in 0..count {
                        let offset = sizes_start + mip * 4;
                        let size = read_i32(bytes, offset)?;
                        if size <= 0 {
                            return Err(invalid_texture(
                                offset,
                                format!("invalid compressed mip size {size}"),
                            ));
                        }
                        sizes.push(usize::try_from(size).map_err(|_| {
                            invalid_texture(offset, "compressed mip size is not representable")
                        })?);
                    }
                    compressed = compression_flag == 1;
                    compressed_mips = Some(sizes);
                }
                _ => {}
            }
        }
    }

    Ok(TextureMetadata {
        flags,
        reflectivity,
        width,
        height,
        depth,
        actual_width,
        actual_height,
        format,
        mip_levels,
        compressed_mips,
        compressed,
        sprite_sheet,
        payload_offset: data.end,
    })
}

fn validate_texture_shape(texture: &TextureMetadata, limits: VtexDecodeLimits) -> Result<()> {
    if texture.width == 0 || texture.height == 0 {
        return Err(invalid_texture(
            texture.payload_offset,
            "texture dimensions must be non-zero",
        ));
    }
    if texture.width > limits.max_dimension || texture.height > limits.max_dimension {
        return Err(SourceAssetError::LimitExceeded {
            kind: "compiled texture dimension",
            actual: u64::from(texture.width.max(texture.height)),
            limit: u64::from(limits.max_dimension),
        });
    }
    let pixels = checked_mul(
        usize::from(texture.width),
        usize::from(texture.height),
        "texture pixel count",
    )?;
    enforce_limit("compiled texture pixel count", pixels, limits.max_pixels)?;
    let decoded = checked_mul(pixels, 4, "decoded texture byte count")?;
    enforce_limit(
        "decoded compiled texture",
        decoded,
        limits.max_decoded_bytes,
    )
}

fn decode_embedded_image(
    bytes: &[u8],
    texture: &TextureMetadata,
    limits: VtexDecodeLimits,
) -> Result<DecodedVtexImage> {
    if texture.mip_levels != 1 || texture.compressed_mips.is_some() {
        return Err(invalid_texture(
            texture.payload_offset,
            "embedded browser images must contain exactly one uncompressed mip",
        ));
    }
    let tail = bytes
        .get(texture.payload_offset..)
        .ok_or_else(|| invalid_texture(texture.payload_offset, "missing texture payload"))?;
    let (mime_type, length) = match texture.format {
        15 | 17 => ("image/jpeg", validated_jpeg_length(tail)?),
        16 | 18 => ("image/png", validated_png_length(tail)?),
        29 | 30 => ("image/webp", validated_webp_length(tail)?),
        _ => {
            return Err(SourceAssetError::UnsupportedCompiledTextureFormat(
                texture.format,
            ));
        }
    };
    enforce_limit(
        "embedded compiled texture image",
        length,
        limits.max_encoded_bytes,
    )?;
    Ok(DecodedVtexImage {
        width: u32::from(texture.actual_width),
        height: u32::from(texture.actual_height),
        mime_type,
        bytes: tail[..length].to_vec(),
    })
}

/// Bytes one level occupies in the payload, LZ4 compressed when smaller.
fn stored_mip_size(texture: &TextureMetadata, level: u8) -> Result<usize> {
    let raw_size = level_bytes(texture, level)?;
    Ok(texture
        .compressed_mips
        .as_ref()
        .map_or(raw_size, |sizes| raw_size.min(sizes[usize::from(level)])))
}

/// Unpacks one level. The payload stores the smallest level first.
fn read_mip(bytes: &[u8], texture: &TextureMetadata, level: u8) -> Result<Vec<u8>> {
    let range = mip_range(texture, level)?;
    let stored = require_range(bytes, range.start, range.len())?;
    unpack_mip(stored, texture, level, range.start)
}

fn mip_range(texture: &TextureMetadata, level: u8) -> Result<Range<usize>> {
    let mut cursor = texture.payload_offset;
    for smaller in (level + 1..texture.mip_levels).rev() {
        let stored_size = stored_mip_size(texture, smaller)?;
        cursor = checked_add(cursor, stored_size, "mip payload offset")?;
    }
    let end = checked_add(cursor, stored_mip_size(texture, level)?, "mip payload end")?;
    Ok(cursor..end)
}

fn unpack_mip(
    stored: &[u8],
    texture: &TextureMetadata,
    level: u8,
    cursor: usize,
) -> Result<Vec<u8>> {
    let raw_size = level_bytes(texture, level)?;
    let stored_size = stored.len();
    if texture.compressed && stored_size < raw_size {
        let mut output = vec![0_u8; raw_size];
        let written = lz4_flex::block::decompress_into(stored, &mut output)
            .map_err(|error| SourceAssetError::TextureDecompression(error.to_string()))?;
        if written != raw_size {
            return Err(SourceAssetError::TextureDecompression(format!(
                "expected {raw_size} bytes, decoded {written}"
            )));
        }
        Ok(output)
    } else {
        if stored_size < raw_size {
            return Err(invalid_texture(
                cursor,
                "uncompressed mip is shorter than its declared format requires",
            ));
        }
        Ok(stored[..raw_size].to_vec())
    }
}

fn mip_size(format: u8, width: u16, height: u16, level: u8) -> Result<usize> {
    let width = usize::from((width >> level).max(1));
    let height = usize::from((height >> level).max(1));
    match format {
        1 | 27 => checked_mul(width.div_ceil(4), height.div_ceil(4), "BC block count")
            .and_then(|blocks| checked_mul(blocks, 8, "BC mip size")),
        2 | 19..=21 => checked_mul(width.div_ceil(4), height.div_ceil(4), "BC block count")
            .and_then(|blocks| checked_mul(blocks, 16, "BC mip size")),
        3 => checked_mul(width, height, "I8 mip size"),
        4 | 28 => checked_mul(width, height, "RGBA mip pixels")
            .and_then(|pixels| checked_mul(pixels, 4, "RGBA mip size")),
        10 => checked_mul(width, height, "RGBA16F mip pixels")
            .and_then(|pixels| checked_mul(pixels, 8, "RGBA16F mip size")),
        22 => checked_mul(width, height, "IA88 mip pixels")
            .and_then(|pixels| checked_mul(pixels, 2, "IA88 mip size")),
        _ => Err(SourceAssetError::UnsupportedCompiledTextureFormat(format)),
    }
}

fn decode_pixels(format: u8, width: usize, height: usize, bytes: &[u8]) -> Result<Vec<u8>> {
    let pixels = checked_mul(width, height, "decoded pixel count")?;
    match format {
        3 => Ok(bytes
            .iter()
            .flat_map(|value| [*value, *value, *value, 255])
            .collect()),
        4 => Ok(bytes.to_vec()),
        22 => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
            .collect()),
        28 => Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
            .collect()),
        1 | 2 | 20 | 21 => {
            let mut decoded = vec![0_u32; pixels];
            let result = match format {
                1 => texture2ddecoder::decode_bc1(bytes, width, height, &mut decoded),
                2 => texture2ddecoder::decode_bc3(bytes, width, height, &mut decoded),
                20 => texture2ddecoder::decode_bc7(bytes, width, height, &mut decoded),
                21 => texture2ddecoder::decode_bc5(bytes, width, height, &mut decoded),
                _ => unreachable!(),
            };
            result.map_err(|message| SourceAssetError::TextureDecompression(message.to_owned()))?;
            Ok(decoded
                .into_iter()
                .flat_map(|pixel| {
                    let bgra = pixel.to_le_bytes();
                    [bgra[2], bgra[1], bgra[0], bgra[3]]
                })
                .collect())
        }
        _ => Err(SourceAssetError::UnsupportedCompiledTextureFormat(format)),
    }
}

fn crop_rgba(bytes: &[u8], source_width: usize, width: usize, height: usize) -> Result<Vec<u8>> {
    if width == source_width
        && checked_mul(width, height, "cropped pixel count")?
            .checked_mul(4)
            .is_some_and(|length| length == bytes.len())
    {
        return Ok(bytes.to_vec());
    }
    let row_bytes = checked_mul(width, 4, "cropped row length")?;
    let source_row_bytes = checked_mul(source_width, 4, "source row length")?;
    let output_length = checked_mul(row_bytes, height, "cropped image length")?;
    let mut output = Vec::with_capacity(output_length);
    for row in 0..height {
        let start = checked_mul(row, source_row_bytes, "source row offset")?;
        output.extend_from_slice(require_range(bytes, start, row_bytes)?);
    }
    Ok(output)
}

fn encode_png(width: u16, height: u16, rgba: &[u8], limits: VtexDecodeLimits) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, u32::from(width), u32::from(height));
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| SourceAssetError::PngEncoding(error.to_string()))?;
        writer
            .write_image_data(rgba)
            .map_err(|error| SourceAssetError::PngEncoding(error.to_string()))?;
        writer
            .finish()
            .map_err(|error| SourceAssetError::PngEncoding(error.to_string()))?;
    }
    enforce_limit("encoded radar PNG", output.len(), limits.max_encoded_bytes)?;
    Ok(output)
}

fn validated_png_length(bytes: &[u8]) -> Result<usize> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if !bytes.starts_with(SIGNATURE) {
        return Err(invalid_texture(0, "embedded PNG signature is invalid"));
    }
    let mut offset = SIGNATURE.len();
    for _ in 0..4_096 {
        require_range(bytes, offset, 12)?;
        let length = usize::try_from(u32::from_be_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .map_err(|_| invalid_texture(offset, "invalid PNG chunk length"))?,
        ))
        .map_err(|_| invalid_texture(offset, "PNG chunk length is not representable"))?;
        let chunk_end = checked_add(offset, checked_add(length, 12, "PNG chunk")?, "PNG")?;
        require_range(bytes, offset, chunk_end - offset)?;
        if &bytes[offset + 4..offset + 8] == b"IEND" {
            if length != 0 {
                return Err(invalid_texture(offset, "PNG IEND chunk is not empty"));
            }
            return Ok(chunk_end);
        }
        offset = chunk_end;
    }
    Err(invalid_texture(offset, "PNG contains too many chunks"))
}

fn validated_jpeg_length(bytes: &[u8]) -> Result<usize> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return Err(invalid_texture(0, "embedded JPEG signature is invalid"));
    }
    bytes
        .windows(2)
        .rposition(|window| window == [0xff, 0xd9])
        .map(|offset| offset + 2)
        .ok_or_else(|| invalid_texture(bytes.len(), "embedded JPEG has no end marker"))
}

fn validated_webp_length(bytes: &[u8]) -> Result<usize> {
    require_range(bytes, 0, 12)?;
    if &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err(invalid_texture(0, "embedded WebP signature is invalid"));
    }
    let size = usize_from_u32(read_u32(bytes, 4)?, 4)?;
    let length = checked_add(8, size, "WebP length")?;
    require_range(bytes, 0, length)?;
    Ok(length)
}

fn enforce_limit(kind: &'static str, actual: usize, limit: usize) -> Result<()> {
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind,
            actual: u64::try_from(actual).unwrap_or(u64::MAX),
            limit: u64::try_from(limit).unwrap_or(u64::MAX),
        });
    }
    Ok(())
}

fn checked_add(left: usize, right: usize, context: &'static str) -> Result<usize> {
    left.checked_add(right)
        .ok_or(SourceAssetError::ArithmeticOverflow(context))
}

fn checked_mul(left: usize, right: usize, context: &'static str) -> Result<usize> {
    left.checked_mul(right)
        .ok_or(SourceAssetError::ArithmeticOverflow(context))
}

fn require_range(bytes: &[u8], offset: usize, length: usize) -> Result<&[u8]> {
    let end = checked_add(offset, length, "compiled texture range")?;
    bytes
        .get(offset..end)
        .ok_or_else(|| invalid_texture(offset, "range exceeds input"))
}

fn require_range_with_end(
    bytes: &[u8],
    offset: usize,
    length: usize,
    allowed_end: usize,
) -> Result<usize> {
    let end = checked_add(offset, length, "compiled texture range")?;
    if end > allowed_end {
        return Err(invalid_texture(
            offset,
            "range exceeds its containing block",
        ));
    }
    require_range(bytes, offset, length)?;
    Ok(end)
}

fn read_u8(bytes: &[u8], offset: usize) -> Result<u8> {
    require_range(bytes, offset, 1).map(|value| value[0])
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let value = require_range(bytes, offset, 2)?;
    Ok(u16::from_le_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let value = require_range(bytes, offset, 4)?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32> {
    let value = require_range(bytes, offset, 4)?;
    Ok(i32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn usize_from_u32(value: u32, offset: usize) -> Result<usize> {
    usize::try_from(value)
        .map_err(|_| invalid_texture(offset, "32-bit value is not representable on this platform"))
}

fn invalid_texture(offset: usize, message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidCompiledTexture {
        offset,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL"]
    fn real_ak_colour_reads_only_its_requested_mip() {
        let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
        let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
        let archive = store.package().expect("game package");
        let path = "weapons/models/ak47/materials/ak47_default_color_psd_5b66a23b.vtex_c";
        let full = archive.read(path).unwrap();
        let old = read_vtex_level(&full, 256).unwrap();
        let selected = read_vtex_archive_level(&archive, path, 256).unwrap();
        assert_eq!(
            (selected.format, selected.width, selected.height),
            (old.format, old.width, old.height)
        );
        assert_eq!(selected.data.len(), old.data.len());
        assert!(
            selected
                .data
                .iter()
                .zip(&old.data)
                .all(|(prefix, full)| prefix == full)
        );
        let limits = VtexDecodeLimits::default();
        let texture = parse_texture_metadata(
            &full,
            parse_resource(&full, limits).unwrap(),
            limits,
            Shape::Flat,
        )
        .unwrap();
        let low_mip = texture.width.ilog2() - selected.width.ilog2();
        let range = mip_range(&texture, u8::try_from(low_mip).unwrap()).unwrap();
        let read = texture.payload_offset.max(4096) + range.len();
        eprintln!(
            "AK HD colour: {} full-entry bytes, {read} upper bound for metadata and 256px mip",
            full.len()
        );
        assert!(read * 30 < full.len());
    }
    use crate::test_support::light_texture;

    fn decode_vtex_normal_roughness(bytes: &[u8], max_edge: u32) -> Result<VtexMipChain> {
        material_chain(
            bytes,
            bytes.len(),
            whole(bytes),
            max_edge,
            TextureUse::NormalRoughness,
            false,
        )
    }

    #[test]
    fn decodes_bgra_texture_and_preserves_rgba_pixels() {
        let resource = build_resource(
            &texture_header(2, 1, 28, 1, &[]),
            &[0, 0, 255, 255, 0, 255, 0, 128],
        );
        let decoded = decode_vtex_to_browser_image(&resource).expect("decode BGRA texture");

        assert_eq!((decoded.width, decoded.height), (2, 1));
        assert_eq!(decoded.mime_type, "image/png");
        assert_eq!(
            decode_png(&decoded.bytes),
            vec![255, 0, 0, 255, 0, 255, 0, 128]
        );
    }

    #[test]
    fn decompresses_lz4_mip_with_declared_output_bound() {
        let raw = [0, 0, 255, 255].repeat(16);
        let compressed = lz4_flex::block::compress(&raw);
        assert!(compressed.len() < raw.len());
        let extra = compressed_mip_extra(compressed.len());
        let resource = build_resource(&texture_header(4, 4, 28, 1, &extra), &compressed);

        let decoded = decode_vtex_to_browser_image(&resource).expect("decode LZ4 texture");
        assert_eq!(decode_png(&decoded.bytes), [255, 0, 0, 255].repeat(16));
    }

    #[test]
    fn decodes_a_bc1_block_without_native_code() {
        let red_block = [0x00, 0xf8, 0x00, 0x00, 0, 0, 0, 0];
        let resource = build_resource(&texture_header(4, 4, 1, 1, &[]), &red_block);
        let decoded = decode_vtex_to_browser_image(&resource).expect("decode BC1 texture");
        let pixels = decode_png(&decoded.bytes);

        assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [255, 0, 0, 255])
        );
    }

    #[test]
    fn rejects_unknown_formats_and_out_of_bounds_blocks() {
        let resource = build_resource(&texture_header(1, 1, 99, 1, &[]), &[0; 4]);
        assert!(matches!(
            decode_vtex_to_browser_image(&resource),
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(99))
        ));

        let mut corrupt = resource;
        corrupt[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            decode_vtex_to_browser_image(&corrupt),
            Err(SourceAssetError::ArithmeticOverflow(_)
                | SourceAssetError::InvalidCompiledTexture { .. })
        ));
    }

    #[test]
    fn enforces_decode_limits_before_allocation() {
        let resource = build_resource(&texture_header(2, 2, 28, 1, &[]), &[0; 16]);
        let limits = VtexDecodeLimits {
            max_pixels: 3,
            ..VtexDecodeLimits::default()
        };
        assert!(matches!(
            decode_vtex_to_browser_image_with_limits(&resource, limits),
            Err(SourceAssetError::LimitExceeded {
                kind: "compiled texture pixel count",
                ..
            })
        ));
    }

    #[test]
    fn hands_through_stored_block_levels_within_the_edge_limit() {
        // 16x4 BC7: 4 blocks, then 2 blocks at 8x2, stored smallest first.
        let large: Vec<u8> = (0..64).collect();
        let small = [9_u8; 32];
        let payload = [small.as_slice(), &large].concat();
        let resource = build_resource(&texture_header(16, 4, 20, 2, &[]), &payload);

        let chain = decode_vtex_mip_chain(&resource, 16).expect("BC7 chain");
        assert_eq!(chain.encoding, VtexEncoding::Bc7);
        assert_eq!(
            chain.mips,
            [
                VtexMip {
                    width: 16,
                    height: 4,
                    data: large,
                },
                VtexMip {
                    width: 8,
                    height: 2,
                    data: small.to_vec(),
                },
            ]
        );
        // Level 1 alone could not be a first level: its height is not whole blocks.
        let lower = decode_vtex_mip_chain(&resource, 15).expect("lower level");
        assert_eq!(lower.encoding, VtexEncoding::Rgba8);
        assert_eq!((lower.mips.len(), lower.mips[0].data.len()), (1, 8 * 2 * 4));
        assert!(matches!(
            decode_vtex_mip_chain(&resource, 4),
            Err(SourceAssetError::LimitExceeded {
                kind: "smallest stored texture mip edge",
                actual: 8,
                limit: 4,
            })
        ));
    }

    #[test]
    fn retains_both_bc5_channels_on_model_surfaces() {
        // One red and one green BC4 block form a BC5 block. Each selector is
        // zero, so the corresponding channel uses the first endpoint.
        let mut block = [0; 16];
        block[0] = 53;
        block[8] = 192;
        let texture = build_resource(&texture_header(4, 4, 21, 1, &[]), &block);
        for usage in [TextureUse::LinearData, TextureUse::NormalRoughness] {
            let chain = decode_model_rg(&texture, 4, usage).expect("model surface");
            assert_eq!(chain.encoding, VtexEncoding::Bc5);
            assert_eq!(chain.mips[0].data, block);
            let rgba = chain.rgba8(0).expect("decoded RG");
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[..2] == [53, 192])
            );
        }
        let map = decode_vtex_normal_roughness(&texture, 4).expect("map normal");
        assert_eq!(map.encoding, VtexEncoding::Rgba8);
    }

    #[test]
    fn reads_the_average_colour_of_the_header() {
        let mut header = texture_header(4, 4, 1, 1, &[]);
        for (channel, value) in [0.25_f32, 0.5, f32::NAN].into_iter().enumerate() {
            header[4 + channel * 4..8 + channel * 4].copy_from_slice(&value.to_le_bytes());
        }
        let chain = decode_vtex_mip_chain(&build_resource(&header, &[0; 8]), 512).expect("chain");
        assert_eq!(
            chain.reflectivity.map(f32::to_bits),
            [0.25_f32, 0.5, 0.0].map(f32::to_bits)
        );
    }

    #[test]
    fn decompresses_each_lz4_level_of_a_chain() {
        let red = [0x00, 0xf8, 0x00, 0x00, 0, 0, 0, 0];
        let blue = [0x1f, 0x00, 0x00, 0x00, 0, 0, 0, 0];
        let large = red.repeat(4);
        let compressed = lz4_flex::block::compress(&large);
        assert!(compressed.len() < large.len());
        // The small level is stored as is because compression would not help.
        let extra = compressed_mips_extra(&[compressed.len(), blue.len()]);
        let payload = [blue.as_slice(), &compressed].concat();
        let resource = build_resource(&texture_header(8, 8, 1, 2, &extra), &payload);

        let chain = decode_vtex_mip_chain(&resource, 512).expect("LZ4 chain");
        assert_eq!(chain.encoding, VtexEncoding::Bc1);
        assert_eq!(chain.mips[0].data, large);
        assert_eq!(chain.mips[1].data, blue);
        assert_eq!(
            chain.rgba8(0).expect("level 0"),
            [255, 0, 0, 255].repeat(64)
        );
        assert_eq!(
            chain.rgba8(1).expect("level 1"),
            [0, 0, 255, 255].repeat(16)
        );
        assert!(chain.rgba8(2).is_err());

        let truncated = &resource[..resource.len() - 1];
        assert!(decode_vtex_mip_chain(truncated, 512).is_err());
        let padded = [resource.as_slice(), &[0]].concat();
        assert!(decode_vtex_mip_chain(&padded, 512).is_err());
    }

    #[test]
    fn decodes_other_formats_and_sizes_to_opaque_or_true_alpha_rgba() {
        // A 6x6 BC1 image is not a whole number of blocks; the block selects
        // the punch-through entry, which stays opaque black here.
        let punched = [0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff].repeat(4);
        let resource = build_resource(&texture_header(6, 6, 1, 1, &[]), &punched);
        let chain = decode_vtex_mip_chain(&resource, 512).expect("NPOT BC1");
        assert_eq!(chain.encoding, VtexEncoding::Rgba8);
        assert_eq!(chain.mips[0].data, [0, 0, 0, 255].repeat(36));

        let resource = build_resource(&texture_header(2, 1, 28, 1, &[]), &[1, 2, 3, 4, 5, 6, 7, 8]);
        let chain = decode_vtex_mip_chain(&resource, 512).expect("BGRA");
        assert_eq!(chain.encoding, VtexEncoding::Rgba8);
        assert_eq!(chain.mips[0].data, [3, 2, 1, 4, 7, 6, 5, 8]);
    }

    #[test]
    fn decodes_mask_levels_to_one_byte_per_texel() {
        // Endpoints 200 and 10, with every 3 bit selector 0 or every one 1.
        let high = [200, 10, 0, 0, 0, 0, 0, 0];
        let low = [200, 10, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24];
        // The 4x4 level is stored first, then the four blocks of the 8x8 one.
        let payload = [low.as_slice(), &high.repeat(4)].concat();
        let resource = build_resource(&texture_header(8, 8, 27, 2, &[]), &payload);

        let mips = decode_vtex_mask_chain(&resource, 512).expect("mask chain");
        assert_eq!(
            mips,
            [
                VtexMip {
                    width: 8,
                    height: 8,
                    data: vec![200; 64],
                },
                VtexMip {
                    width: 4,
                    height: 4,
                    data: vec![10; 16],
                },
            ]
        );
        assert!(matches!(
            decode_vtex_mip_chain(&resource, 512),
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(27))
        ));
        let colour = build_resource(&texture_header(4, 4, 1, 1, &[]), &[0; 8]);
        assert!(matches!(
            decode_vtex_mask_chain(&colour, 512),
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(1))
        ));
    }

    /// `texture_header` arranged by `flags`, with `depth` slices.
    fn shaped_header(size: [u16; 3], format: u8, mip_levels: u8, flags: u16) -> Vec<u8> {
        let mut header = texture_header(size[0], size[1], format, mip_levels, &[]);
        header[2..4].copy_from_slice(&flags.to_le_bytes());
        header[24..26].copy_from_slice(&size[2].to_le_bytes());
        header
    }

    #[test]
    fn reads_the_largest_lightmap_level_that_fits() {
        // An 8x8 BC6H array of one layer: four blocks after one, smallest first.
        let small: Vec<u8> = (100..116).collect();
        let large: Vec<u8> = (0..64).collect();
        let payload = [small.as_slice(), &large].concat();
        let header = shaped_header([8, 8, 1], 19, 2, FLAG_TEXTURE_ARRAY);
        let resource = build_resource(&header, &payload);

        let level = read_vtex_lightmap(&resource, 4096).expect("whole");
        assert_eq!(
            (level.format, level.width, level.height, level.depth),
            (VtexBlockFormat::Bc6h, 8, 8, 1)
        );
        assert_eq!(level.data, large);
        let lower = read_vtex_lightmap(&resource, 7).expect("smaller");
        assert_eq!((lower.width, lower.height, lower.data), (4, 4, small));
        assert!(matches!(
            read_vtex_lightmap(&resource, 3),
            Err(SourceAssetError::LimitExceeded { actual: 4, .. })
        ));
        // A truncated payload is not read short.
        assert!(read_vtex_lightmap(&resource[..resource.len() - 1], 4096).is_err());
        // The material path still refuses an array.
        assert!(decode_vtex_mip_chain(&resource, 512).is_err());

        for (format, expected, length) in [
            (27, VtexBlockFormat::Bc4, 8),
            (20, VtexBlockFormat::Bc7, 16),
            (21, VtexBlockFormat::Bc5, 16),
        ] {
            let header = shaped_header([4, 4, 1], format, 1, 0);
            let level = read_vtex_lightmap(&build_resource(&header, &vec![7; length]), 4096)
                .expect("format");
            assert_eq!((level.format, level.data.len()), (expected, length));
        }
        let colour = build_resource(&shaped_header([4, 4, 1], 1, 1, 0), &[0; 8]);
        assert!(matches!(
            read_vtex_lightmap(&colour, 4096),
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(1))
        ));
        let cube = shaped_header([4, 4, 1], 19, 1, FLAG_CUBE_TEXTURE);
        assert!(read_vtex_lightmap(&build_resource(&cube, &[0; 16]), 4096).is_err());
    }

    /// Serves `resource` and fails the test when asked for a byte past `end`.
    fn strict(resource: &[u8], end: usize) -> impl FnOnce(Range<usize>) -> Result<Vec<u8>> + '_ {
        move |range| {
            assert!(range.end <= end, "read {range:?} past the levels kept");
            Ok(resource[range].to_vec())
        }
    }

    #[test]
    fn reads_no_level_larger_than_the_one_kept() {
        // Stored smallest first: the 8x2 BC7 level, then the 16x4 one.
        let payload = [[9_u8; 32].as_slice(), &(0..64).collect::<Vec<u8>>()].concat();
        let resource = build_resource(&texture_header(16, 4, 20, 2, &[]), &payload);
        let offset = resource.len() - payload.len();
        let head = &resource[..offset];
        for (max_edge, end) in [(8, offset + 32), (16, resource.len())] {
            assert_eq!(
                material_chain(
                    head,
                    resource.len(),
                    strict(&resource, end),
                    max_edge,
                    TextureUse::Colour,
                    false,
                )
                .unwrap(),
                decode_vtex_mip_chain(&resource, max_edge).unwrap()
            );
        }

        let low = [200, 10, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24];
        let payload = [low.as_slice(), &[0; 32]].concat();
        let resource = build_resource(&texture_header(8, 8, 27, 2, &[]), &payload);
        let offset = resource.len() - payload.len();
        assert_eq!(
            mask_chain(
                &resource[..offset],
                resource.len(),
                strict(&resource, offset + 8),
                4
            )
            .unwrap(),
            decode_vtex_mask_chain(&resource, 4).unwrap()
        );

        let payload = [(100..116).collect::<Vec<u8>>(), (0..64).collect()].concat();
        let header = shaped_header([8, 8, 1], 19, 2, FLAG_TEXTURE_ARRAY);
        let resource = build_resource(&header, &payload);
        let offset = resource.len() - payload.len();
        assert_eq!(
            lightmap_level(
                &resource[..offset],
                resource.len(),
                strict(&resource, offset + 16),
                7
            )
            .unwrap(),
            read_vtex_lightmap(&resource, 7).unwrap()
        );
    }

    #[test]
    fn a_packaged_texture_is_read_in_part_but_damage_that_stops_it_still_fails() {
        use crate::{
            material::decode_compiled_texture,
            test_support::{TestEntry, TestLocation, write_vpk},
        };

        // A 128x128 BC7 texture whose 64x64 level ends past the first read.
        let payload = [vec![1_u8; 4096], vec![2; 16384]].concat();
        let resource = build_resource(&texture_header(128, 128, 20, 2, &[]), &payload);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("pak01_dir.vpk");
        write_vpk(
            &path,
            &[TestEntry::new(
                "materials/t.vtex_c",
                &[],
                &resource,
                TestLocation::Inline,
            )],
        );
        let decode = |max_edge| {
            let archive = VpkArchive::open(&path).unwrap();
            decode_compiled_texture(&[&archive], "materials/t.vtex", |head, length, read| {
                material_chain(head, length, read, max_edge, TextureUse::Colour, false)
            })
        };
        let kept = decode(64).unwrap();
        assert_eq!((kept.mips[0].width, kept.mips[0].data.len()), (64, 4096));
        assert_eq!(decode(128).unwrap().mips.len(), 2);

        let mut package = std::fs::read(&path).unwrap();
        let start = package.len() - resource.len();
        // Damage to a level that is not read goes unseen; read whole, it fails.
        package[start + resource.len() - 1] ^= 1;
        std::fs::write(&path, &package).unwrap();
        assert_eq!(decode(64).unwrap(), kept);
        assert!(matches!(
            decode(128),
            Err(SourceAssetError::CrcMismatch { .. })
        ));
        // Damage that stops a part from decoding is reported as the package's.
        // The format code, 26 bytes into the DATA block at 28.
        package[start + 54] = 99;
        std::fs::write(&path, &package).unwrap();
        assert!(matches!(
            decode(64),
            Err(SourceAssetError::CrcMismatch { .. })
        ));
        let archive = VpkArchive::open(&path).unwrap();
        assert!(matches!(
            decode_compiled_texture(&[&archive], "materials/missing.vtex", |_, _, _| Ok(())),
            Err(SourceAssetError::EntryNotFound(_))
        ));
    }

    #[test]
    fn reads_the_cube_levels_within_the_edge_limit_down_to_one_block() {
        // An 8x8 cube with levels of 8, 4, 2 and 1 texels, stored smallest
        // first, each level six faces of BC6H blocks.
        let sizes = [1, 2, 4, 8_u32];
        let payload = sizes
            .iter()
            .flat_map(|&edge| {
                let blocks = edge.div_ceil(4).pow(2) as usize;
                vec![u8::try_from(edge).unwrap(); 6 * blocks * 16]
            })
            .collect::<Vec<_>>();
        let mut texture = light_texture(19, [8, 8, 1], FLAG_CUBE_TEXTURE, &payload);
        // The level count follows the format byte in the header.
        let header = texture.len() - payload.len() - TEXTURE_HEADER_LENGTH;
        texture[header + 27] = 4;
        let cube = read_vtex_cube(&texture, 512).expect("cube");
        assert_eq!(cube.size, 8);
        assert_eq!(cube.levels, [vec![8; 6 * 64], vec![4; 6 * 16]]);
        assert_eq!(read_vtex_cube(&texture, 4).expect("cube").size, 4);
        assert!(read_vtex_cube(&texture, 2).is_err());
        // Another format, and a texture that is no cube.
        let other = light_texture(20, [4, 4, 1], FLAG_CUBE_TEXTURE, &[0; 96]);
        assert!(matches!(
            read_vtex_cube(&other, 512),
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(20))
        ));
        let flat = light_texture(19, [4, 4, 1], 0, &[0; 16]);
        assert!(read_vtex_cube(&flat, 512).is_err());
    }

    #[test]
    fn reads_every_slice_of_a_volume() {
        // Three slices of one BC7 block each.
        let slices = [[1_u8; 16], [2; 16], [3; 16]].concat();
        let header = shaped_header([4, 4, 3], 20, 1, FLAG_VOLUME_TEXTURE);
        let volume =
            read_vtex_volume(&build_resource(&header, &slices), usize::MAX).expect("volume");
        assert_eq!((volume.width, volume.height, volume.depth), (4, 4, 3));
        assert_eq!(volume.data, slices);

        // One LZ4 block holds all the slices of a level.
        let compressed = lz4_flex::block::compress(&slices);
        assert!(compressed.len() < slices.len());
        let mut header = texture_header(4, 4, 20, 1, &compressed_mip_extra(compressed.len()));
        header[2..4].copy_from_slice(&FLAG_VOLUME_TEXTURE.to_le_bytes());
        header[24..26].copy_from_slice(&3_u16.to_le_bytes());
        let resource = build_resource(&header, &compressed);
        assert_eq!(
            read_vtex_volume(&resource, usize::MAX)
                .expect("LZ4 volume")
                .data,
            slices
        );
        assert!(read_vtex_lightmap(&resource, 4096).is_err());

        let flat = build_resource(&shaped_header([4, 4, 1], 20, 1, 0), &[0; 16]);
        assert!(read_vtex_volume(&flat, usize::MAX).is_err());
    }

    #[test]
    fn filters_oversized_linear_textures_with_no_authored_preview_mip() {
        let mut blocks = [0u8; 16];
        blocks[0] = 40;
        blocks[8] = 160;
        let mask = build_resource(&texture_header(8, 4, 27, 1, &[]), &blocks);
        let levels = decode_vtex_mask_chain(&mask, 2).expect("BC4 without a small mip");
        assert_eq!(
            levels[0],
            VtexMip {
                width: 2,
                height: 1,
                data: vec![40, 160]
            }
        );
        assert_eq!(levels[1].data, [100]);

        let pixels: Vec<u8> = [[16, 128, 80, 255], [144, 96, 40, 255], [80, 64, 0, 255]].concat();
        let normal = build_resource(&texture_header(3, 1, 4, 1, &[]), &pixels);
        let chain = decode_vtex_normal_roughness(&normal, 1).expect("non-power-of-two normal");
        assert_eq!(chain.encoding, VtexEncoding::Rgba8);
        assert_eq!(chain.mips[0].data, [80, 96, 40, 255]);
        assert!(decode_vtex_normal_roughness(&normal, 0).is_err());
    }

    #[test]
    fn keeps_stored_size_for_constant_display_rectangles_and_refuses_padding() {
        let block = [0_u8; 8];
        let constant = build_resource(
            &texture_header(4, 4, 1, 1, &display_rect_extra(1, 1)),
            &block,
        );
        let chain = decode_vtex_mip_chain(&constant, 512).expect("constant");
        assert_eq!((chain.mips[0].width, chain.mips[0].height), (4, 4));

        // A rectangle larger than the stored size is the source image's.
        let halved = build_resource(
            &texture_header(4, 4, 1, 1, &display_rect_extra(8, 8)),
            &block,
        );
        assert!(decode_vtex_mip_chain(&halved, 512).is_ok());

        let padded = build_resource(
            &texture_header(4, 4, 1, 1, &display_rect_extra(3, 2)),
            &block,
        );
        assert!(decode_vtex_mip_chain(&padded, 512).is_err());
    }

    #[test]
    fn refuses_textures_that_are_not_plain_colour() {
        let block = [0_u8; 16];
        let mut ycocg = texture_header(4, 4, 2, 1, &[]);
        ycocg[2..4].copy_from_slice(&FLAG_YCOCG_DXT5.to_le_bytes());
        let mut cube = texture_header(4, 4, 2, 1, &[]);
        cube[2..4].copy_from_slice(&FLAG_CUBE_TEXTURE.to_le_bytes());
        let mut sheet = display_rect_extra(4, 4);
        sheet[..4].copy_from_slice(&EXTRA_SPRITE_SHEET.to_le_bytes());
        for header in [&ycocg, &cube, &texture_header(4, 4, 2, 1, &sheet)] {
            assert!(decode_vtex_mip_chain(&build_resource(header, &block), 512).is_err());
        }
        // A sheet is read only for a material that steps through it; its other
        // faults still count.
        let atlas = build_resource(&texture_header(4, 4, 2, 1, &sheet), &block);
        assert!(decode_vtex_atlas_chain(&atlas, 512).is_ok());
        assert!(decode_vtex_atlas_chain(&build_resource(&ycocg, &block), 512).is_err());
        // Two-channel block formats are normal maps, never colour.
        let normal = build_resource(&texture_header(4, 4, 21, 1, &[]), &block);
        assert!(matches!(
            decode_vtex_mip_chain(&normal, 512),
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(21))
        ));

        let edit_info = |step: &str| {
            Kv3Value::Object(
                [(
                    "m_SpecialDependencies".to_owned(),
                    Kv3Value::Array(vec![Kv3Value::Object(
                        [("m_String".to_owned(), Kv3Value::String(step.to_owned()))].into(),
                    )]),
                )]
                .into(),
            )
        };
        let converted = edit_info("Texture Compiler Version Image YCoCg Conversion");
        assert!(
            colour_conversion(&converted, TextureUse::Colour)
                .expect("steps")
                .is_some()
        );
        let hemi = edit_info("Texture Compiler Version HemiOctIsoRoughness");
        assert!(
            colour_conversion(&hemi, TextureUse::Colour)
                .expect("steps")
                .is_some()
        );
        assert!(
            colour_conversion(&hemi, TextureUse::NormalRoughness)
                .expect("steps")
                .is_none()
        );
        assert!(
            colour_conversion(&converted, TextureUse::NormalRoughness)
                .expect("steps")
                .is_some()
        );
        let mapped = decode_vtex_normal_roughness(&normal, 512).expect("raw BC5 channels");
        assert_eq!(mapped.encoding, VtexEncoding::Rgba8);
        assert_eq!(mapped.mips[0].data.len(), 4 * 4 * 4);
        let plain = edit_info("Texture Compiler Version Mip Box");
        assert_eq!(
            colour_conversion(&plain, TextureUse::Colour).expect("steps"),
            None
        );
    }

    fn display_rect_extra(width: u16, height: u16) -> Vec<u8> {
        let mut extra = Vec::new();
        for value in [EXTRA_METADATA, 8, 6] {
            extra.extend_from_slice(&value.to_le_bytes());
        }
        for value in [0, width, height] {
            extra.extend_from_slice(&value.to_le_bytes());
        }
        extra
    }

    /// Stored sizes listed from the largest level down.
    fn compressed_mips_extra(sizes: &[usize]) -> Vec<u8> {
        let word = |value: usize| u32::try_from(value).expect("fixture size").to_le_bytes();
        let mut extra = Vec::new();
        extra.extend_from_slice(&EXTRA_COMPRESSED_MIP_SIZE.to_le_bytes());
        for value in [8, 12 + 4 * sizes.len(), 1, 8, sizes.len()] {
            extra.extend_from_slice(&word(value));
        }
        for size in sizes {
            extra.extend_from_slice(&word(*size));
        }
        extra
    }

    fn texture_header(
        width: u16,
        height: u16,
        format: u8,
        mip_levels: u8,
        extra: &[u8],
    ) -> Vec<u8> {
        let mut data = Vec::with_capacity(TEXTURE_HEADER_LENGTH + extra.len());
        data.extend_from_slice(&1_u16.to_le_bytes());
        data.extend_from_slice(&0_u16.to_le_bytes());
        data.extend_from_slice(&[0; 16]);
        data.extend_from_slice(&width.to_le_bytes());
        data.extend_from_slice(&height.to_le_bytes());
        data.extend_from_slice(&1_u16.to_le_bytes());
        data.push(format);
        data.push(mip_levels);
        data.extend_from_slice(&0_u32.to_le_bytes());
        data.extend_from_slice(&(if extra.is_empty() { 0_u32 } else { 8 }).to_le_bytes());
        data.extend_from_slice(&u32::from(!extra.is_empty()).to_le_bytes());
        data.extend_from_slice(extra);
        data
    }

    fn compressed_mip_extra(compressed_size: usize) -> Vec<u8> {
        let mut extra = Vec::new();
        extra.extend_from_slice(&EXTRA_COMPRESSED_MIP_SIZE.to_le_bytes());
        extra.extend_from_slice(&8_u32.to_le_bytes());
        extra.extend_from_slice(&12_u32.to_le_bytes());
        extra.extend_from_slice(&1_u32.to_le_bytes());
        extra.extend_from_slice(&8_u32.to_le_bytes());
        extra.extend_from_slice(&1_u32.to_le_bytes());
        extra.extend_from_slice(
            &u32::try_from(compressed_size)
                .expect("compressed fixture size")
                .to_le_bytes(),
        );
        extra
    }

    fn build_resource(data: &[u8], payload: &[u8]) -> Vec<u8> {
        let data_offset = 28_usize;
        let declared_size = data_offset + data.len();
        let mut resource = Vec::with_capacity(declared_size + payload.len());
        resource.extend_from_slice(
            &u32::try_from(declared_size)
                .expect("fixture resource size")
                .to_le_bytes(),
        );
        resource.extend_from_slice(&12_u16.to_le_bytes());
        resource.extend_from_slice(&1_u16.to_le_bytes());
        resource.extend_from_slice(&8_u32.to_le_bytes());
        resource.extend_from_slice(&1_u32.to_le_bytes());
        resource.extend_from_slice(b"DATA");
        resource.extend_from_slice(&8_u32.to_le_bytes());
        resource.extend_from_slice(
            &u32::try_from(data.len())
                .expect("fixture DATA size")
                .to_le_bytes(),
        );
        resource.extend_from_slice(data);
        resource.extend_from_slice(payload);
        resource
    }

    fn decode_png(bytes: &[u8]) -> Vec<u8> {
        let decoder = png::Decoder::new(Cursor::new(bytes));
        let mut reader = decoder.read_info().expect("read PNG header");
        let mut output = vec![0; reader.output_buffer_size().expect("PNG output bound")];
        let info = reader.next_frame(&mut output).expect("decode PNG");
        output.truncate(info.buffer_size());
        output
    }
}
