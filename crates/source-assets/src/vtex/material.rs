use std::ops::Range;

use crate::{Kv3Value, Resource, Result, SourceAssetError, decode_kv3};

use super::{
    FLAG_LINEAR_API_TEXTURE, FLAG_YCOCG_DXT5, Shape, TextureMetadata, TextureUse, VtexDecodeLimits,
    VtexEncoding, VtexMip, VtexMipChain,
    archive::{texture_prefix, whole},
    browser::decode_material_pixels,
    header::{
        enforce_limit, invalid_texture, level_size, mip_range, parse_resource,
        parse_texture_metadata, read_mip, validate_payload_length, validate_texture_shape,
    },
};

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

/// Reads a colour texture chain up to `max_edge`, box-filtering down when a
/// repacked single-mip texture has no smaller stored level.
pub(crate) fn decode_vtex_colour_bounded(bytes: &[u8], max_edge: u32) -> Result<VtexMipChain> {
    match decode_vtex_mip_chain(bytes, max_edge) {
        Err(SourceAssetError::LimitExceeded {
            kind: "smallest stored texture mip edge",
            ..
        }) => {
            let limits = VtexDecodeLimits::default();
            let data = parse_resource(bytes, limits)?;
            let texture = parse_texture_metadata(bytes, data, limits, Shape::Flat)?;
            let (width, height) = level_size(&texture, texture.mip_levels - 1);
            let stored = read_mip(bytes, &texture, texture.mip_levels - 1)?;
            let mut pixels =
                decode_material_pixels(texture.format, width as usize, height as usize, &stored)?;
            if texture.flags & FLAG_YCOCG_DXT5 != 0 {
                ycocg_to_rgb(&mut pixels);
            }
            Ok(VtexMipChain {
                encoding: VtexEncoding::Rgba8,
                mips: filtered_levels::<4>(
                    &VtexMip {
                        width,
                        height,
                        data: pixels,
                    },
                    max_edge,
                ),
                reflectivity: texture.reflectivity,
                linear: texture.flags & FLAG_LINEAR_API_TEXTURE != 0,
            })
        }
        other => other,
    }
}

/// Reads the linear average colour (`reflectivity`) from the `.vtex_c` header
/// without decoding any pixel payloads.
pub(crate) fn vtex_reflectivity(bytes: &[u8]) -> Result<[f32; 3]> {
    let limits = VtexDecodeLimits::default();
    let data = parse_resource(bytes, limits)?;
    let texture = parse_texture_metadata(bytes, data, limits, Shape::Flat)?;
    Ok(texture.reflectivity)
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

/// Preserves RGTC blocks for both the `HemiOct` normal and linear R/G
/// roughness/metalness pair. The two slots accept different compiler steps.
pub(crate) fn decode_model_rg(
    bytes: &[u8],
    max_edge: u32,
    usage: TextureUse,
) -> Result<VtexMipChain> {
    material_chain(bytes, bytes.len(), whole(bytes), max_edge, usage, true)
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
    let ycocg = texture.flags & FLAG_YCOCG_DXT5 != 0;
    let linear = texture.flags & FLAG_LINEAR_API_TEXTURE != 0;
    let decode = |stored: &[u8], width: u32, height: u32| {
        let mut data =
            decode_material_pixels(texture.format, width as usize, height as usize, stored)?;
        if ycocg {
            ycocg_to_rgb(&mut data);
        }
        Ok::<_, SourceAssetError>(data)
    };

    let (width, height) = level_size(&texture, base);
    if width.max(height) > max_edge {
        let stored = read_mip(bytes, &texture, base)?;
        let data = decode(&stored, width, height)?;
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
            linear,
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
        // YCoCg blocks only hold colour once converted per texel.
        _ if ycocg => VtexEncoding::Rgba8,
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
                decode(&stored, width, height)?
            } else {
                stored.into_owned()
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
        linear,
    })
}

/// Undoes `PANORAMA_CONVERT_TO_YCOCG_DXT5` on decoded DXT5 texels: R = Co,
/// G = Cg, B = scale, A = Y (`ValveResourceFormat` `TextureDecoders`).
pub(super) fn ycocg_to_rgb(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let scale = f32::from((pixel[2] >> 3) + 1);
        let co = (f32::from(pixel[0]) - 128.0) / scale;
        let cg = (f32::from(pixel[1]) - 128.0) / scale;
        let y = f32::from(pixel[3]);
        // Clamped to 0..=255 first, so the cast is exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let channel = |value: f32| value.round().clamp(0.0, 255.0) as u8;
        *pixel = [
            channel(y + co - cg),
            channel(y + cg),
            channel(y - co - cg),
            255,
        ];
    }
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

pub(super) fn bounded_level<const CHANNELS: usize>(source: &VtexMip, max_edge: u32) -> VtexMip {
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
    validate_material_texture(head, &texture, usage, length, true)?;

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

/// Refuses every texture whose stored texels are not what a sampler would read,
/// so that none is drawn wrongly without notice.
pub(super) fn validate_material_texture(
    bytes: &[u8],
    texture: &TextureMetadata,
    usage: TextureUse,
    payload_length: usize,
    decodes_ycocg: bool,
) -> Result<()> {
    let unsupported = |message: String| Err(invalid_texture(texture.payload_offset, message));
    let ycocg = texture.flags & FLAG_YCOCG_DXT5 != 0;
    if ycocg && !(decodes_ycocg && texture.format == 2) {
        return unsupported("YCoCg colour is only decoded from DXT5 material chains".to_owned());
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
        && let Some(step) = colour_conversion(&decode_kv3(block.data)?, usage, ycocg)?
    {
        return unsupported(format!("compiler step {step:?} is not supported"));
    }

    validate_payload_length(payload_length, texture)
}

/// The compiler records encodings that a shader has to undo only in the edit
/// information.
pub(super) fn colour_conversion(
    edit_info: &Kv3Value,
    usage: TextureUse,
    ycocg_decoded: bool,
) -> Result<Option<&str>> {
    let Some(dependencies) = edit_info.get("m_SpecialDependencies") else {
        return Ok(None);
    };
    for dependency in dependencies.array()? {
        let step = dependency.field("m_String")?.string()?;
        if (step.contains("YCoCg") && !ycocg_decoded)
            || (step.contains("HemiOct") && usage != TextureUse::NormalRoughness)
        {
            return Ok(Some(step));
        }
    }
    Ok(None)
}
