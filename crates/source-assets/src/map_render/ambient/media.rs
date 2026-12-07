use super::{
    AssetSource, Point,
    effect::SnapshotPoint,
    optional_asset,
    vpcf::{array, string},
};
use crate::{
    Result, VtexEncoding, decode_vtex_mask_chain, decode_vtex_mip_chain,
    vtex::{decode_vtex_linear_chain, read_vtex_level},
};

pub(super) fn cable_material(source: &mut impl AssetSource, path: &str) -> Result<Option<[f32; 9]>> {
    let Some(material) = optional_asset(source.data(path.trim_end_matches("_c")))? else {
        return Ok(None);
    };
    if !matches!(
        string(&material, "m_shaderName"),
        Some("cables.vfx" | "cables")
    ) {
        return Ok(None);
    }
    let param = |array_name, name| {
        array(&material, array_name)
            .iter()
            .find(|value| string(value, "m_name") == Some(name))
    };
    let mut load = |key| {
        param("m_textureParams", key)
            .and_then(|value| string(value, "m_pValue"))
            .map(|path| optional_asset(source.compiled(path.trim_end_matches("_c"))))
            .transpose()
            .map(Option::flatten)
    };
    let channels = |chain: crate::VtexMipChain| {
        let data = &chain.mips[0].data;
        [data[0], data[1], data[2], data[3]].map(|byte| f32::from(byte) / 255.0)
    };
    // Subpixel cables use the final VTEX mip. The compiled placeholder
    // material already has constant color, neutral normal and unit AO.
    let color = cable_bc7_mip(load("g_tColor")?)?.unwrap_or([1.0, 1.0, 1.0, 0.0]);
    let normal =
        cable_bc7_mip(load("g_tNormal")?)?.unwrap_or([128.0 / 255.0, 128.0 / 255.0, 0.5, 1.0]);
    let ao = load("g_tAmbientOcclusion")?.map_or(1.0, |bytes| {
        if let Ok(mips) = decode_vtex_mask_chain(&bytes, 1) {
            return f32::from(mips[0].data[0]) / 255.0;
        }
        decode_vtex_linear_chain(&bytes, 1).map_or(1.0, |chain| channels(chain)[0])
    });
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the render material stores f32 parameters"
    )]
    let reflectance = param("m_floatParams", "g_flReflectance")
        .and_then(|value| value.get("m_flValue")?.float().ok())
        .unwrap_or(0.04) as f32;
    Ok(Some([
        color[0],
        color[1],
        color[2],
        color[3],
        normal[0],
        normal[1],
        normal[2],
        reflectance,
        ao,
    ]))
}

fn cable_bc7_mip(bytes: Option<Vec<u8>>) -> Result<Option<[f32; 4]>> {
    let Some(bytes) = bytes else { return Ok(None) };
    let level = read_vtex_level(&bytes, 1)?;
    if level.format != 20 || level.width > 4 || level.height > 4 {
        return Ok(None);
    }
    // Both color and HemiOctAnisoRoughness carry raw BC7 blocks.
    let mut texels = [0_u32; 16];
    texture2ddecoder::decode_bc7(
        &level.data,
        level.width as usize,
        level.height as usize,
        &mut texels,
    )
    .map_err(|error| crate::SourceAssetError::TextureDecompression(error.into()))?;
    let mut sum = [0_u16; 4];
    let count =
        u8::try_from(level.width * level.height).expect("one BC7 block has at most 16 texels");
    for texel in &texels[..usize::from(count)] {
        let [b, g, r, a] = texel.to_le_bytes();
        for (sum, byte) in sum.iter_mut().zip([r, g, b, a]) {
            *sum += u16::from(byte);
        }
    }
    Ok(Some(sum.map(|value| {
        f32::from(value) / (255.0 * f32::from(count))
    })))
}

/// Reduce standalone `VTex` sprites to a small coverage mask. Sprite sheets need
/// sequence selection and use the procedural coverage in the Web renderer.
pub(super) fn sprite_mask(bytes: &[u8]) -> Option<String> {
    const EDGE: usize = 16;
    let chain = decode_vtex_mip_chain(bytes, 64).ok()?;
    let mip = chain
        .mips
        .iter()
        .min_by_key(|mip| mip.width.max(mip.height).abs_diff(16))?;
    let (width, height) = (mip.width as usize, mip.height as usize);
    let alpha = if chain.encoding == VtexEncoding::Rgba8 {
        mip.data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[3])
            .collect::<Vec<_>>()
    } else {
        let decode = match chain.encoding {
            VtexEncoding::Bc3 => texture2ddecoder::decode_bc3,
            VtexEncoding::Bc7 => texture2ddecoder::decode_bc7,
            _ => return None,
        };
        let mut rgba = vec![0; width * height];
        decode(&mip.data, width, height, &mut rgba).ok()?;
        rgba.into_iter()
            .map(|pixel| pixel.to_le_bytes()[3])
            .collect()
    };
    if alpha.iter().all(|&value| value == 255) || alpha.iter().all(|&value| value == 0) {
        return None;
    }
    let mut mask = String::with_capacity(EDGE * EDGE);
    for y in 0..EDGE {
        for x in 0..EDGE {
            let offset = (y * height / EDGE) * width + x * width / EDGE;
            mask.push(char::from(
                b"0123456789abcdef"[usize::from(alpha[offset] >> 4)],
            ));
        }
    }
    Some(mask)
}

pub(super) fn read_snapshot(
    source: &mut impl AssetSource,
    path: &str,
) -> Result<Option<Vec<SnapshotPoint>>> {
    let bytes = optional_asset(source.compiled(path.trim_end_matches("_c")))?;
    Ok(bytes.as_deref().and_then(snapshot_points))
}

fn snapshot_points(bytes: &[u8]) -> Option<Vec<SnapshotPoint>> {
    fn triplets(stream: &[u8]) -> impl Iterator<Item = Point> + '_ {
        stream.as_chunks::<12>().0.iter().map(|bytes| {
            bytes
                .as_chunks::<4>()
                .0
                .first_chunk::<3>()
                .unwrap()
                .map(f32::from_le_bytes)
        })
    }
    let resource = crate::Resource::parse(bytes).ok()?;
    let data = crate::kv3::decode_kv3(resource.required(*b"DATA").ok()?.data).ok()?;
    let count = usize::try_from(data.get("num_particles")?.integer().ok()?).ok()?;
    let points = unpack_snapshot(resource.required(*b"SNAP").ok()?.data)?;
    let stream = |name, kind| {
        let attribute = array(&data, "attributes").iter().find(|entry| {
            string(entry, "name") == Some(name) && string(entry, "type") == Some(kind)
        })?;
        let index = |key| usize::try_from(attribute.get(key)?.integer().ok()?).ok();
        let offset = index("data_offset")?;
        points.get(offset..offset.checked_add(index("data_size")?)?)
    };
    let positions = stream("position", "float3")?;
    let colors = stream("color", "float3")?;
    let radii = stream("radius", "float")?;
    if positions.len() != count.checked_mul(12)?
        || colors.len() != positions.len()
        || radii.len() != count.checked_mul(4)?
    {
        return None;
    }
    let mut result = Vec::with_capacity(count);
    for (i, (position, color)) in triplets(positions).zip(triplets(colors)).enumerate() {
        let radius = f32::from_le_bytes(radii[i * 4..][..4].try_into().ok()?);
        if position
            .into_iter()
            .chain(color)
            .chain([radius])
            .all(f32::is_finite)
        {
            result.push(SnapshotPoint {
                position,
                color,
                radius,
            });
        }
    }
    (!result.is_empty()).then_some(result)
}

// Valve block compression used by SNAP. Format reference is
// ValveResourceFormat's Compression/BlockCompress.cs (see crate license).
pub(super) fn unpack_snapshot(bytes: &[u8]) -> Option<Vec<u8>> {
    let (header, mut input) = bytes.split_first_chunk()?;
    let header = u32::from_le_bytes(*header);
    let size = usize::try_from(header & 0x7fff_ffff).ok()?;
    if size > 1024 * 1024 {
        return None;
    }
    if header & 0x8000_0000 != 0 {
        return Some(input.get(..size)?.to_vec());
    }
    let mut output = Vec::with_capacity(size);
    while output.len() < size {
        let (mask, rest) = input.split_first_chunk()?;
        input = rest;
        let bits = u16::from_le_bytes(*mask);
        for token in 0..16 {
            if output.len() == size {
                break;
            }
            if bits & (1 << token) == 0 {
                let (literal, rest) = input.split_first()?;
                output.push(*literal);
                input = rest;
            } else {
                let (reference, rest) = input.split_first_chunk()?;
                input = rest;
                let reference = usize::from(u16::from_le_bytes(*reference));
                let distance = (reference >> 4) + 1;
                let length = (reference & 15) + 3;
                let start = output.len().checked_sub(distance)?;
                if length > size - output.len() {
                    return None;
                }
                for index in start..start + length {
                    output.push(output[index]);
                }
            }
        }
    }
    Some(output)
}
