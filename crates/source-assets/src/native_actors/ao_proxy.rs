use serde::{Deserialize, Serialize};

use super::{
    markup::{block, scalar, value},
    model_invalid,
};
use crate::{
    Cs2AssetStore, Kv3Value, Resource, Result, SourceAssetError, VpkArchive, map_render::pose::Bone,
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct NativeAoCapsule {
    pub bone: usize,
    pub radius: f32,
    pub points: [[f32; 3]; 2],
}

pub(super) fn capsules(data: &Kv3Value, bones: &[Bone]) -> Result<Vec<NativeAoCapsule>> {
    let Some(list) = data
        .get("m_modelInfo")
        .and_then(|v| v.get("m_keyValueText"))
        .and_then(|v| v.string().ok())
        .and_then(|s| value(s, "ao_proxy_capsule_list"))
    else {
        return Ok(Vec::new());
    };
    let invalid = || model_invalid("invalid ao_proxy_capsule_list");
    let (mut items, _) = block(list, '[', ']').ok_or_else(invalid)?;
    let mut result = Vec::new();
    while !items
        .trim_matches(|c: char| c.is_ascii_whitespace() || c == ',')
        .is_empty()
    {
        let (item, rest) = block(items, '{', '}').ok_or_else(invalid)?;
        items = rest;
        let name = value(item, "bonename")
            .and_then(|s| s.strip_prefix('"'))
            .and_then(|s| s.split_once('"'))
            .ok_or_else(invalid)?
            .0;
        let Some(bone) = bones.iter().position(|b| b.name.eq_ignore_ascii_case(name)) else {
            continue;
        };
        let radius = value(item, "radius")
            .and_then(scalar::<f32>)
            .filter(|r| r.is_finite() && *r > 0.)
            .ok_or_else(invalid)?;
        let point = |key| -> Result<[f32; 3]> {
            let (coords, _) =
                block(value(item, key).ok_or_else(invalid)?, '[', ']').ok_or_else(invalid)?;
            let mut fields = coords.split(',');
            let mut xyz = [0.; 3];
            for x in &mut xyz {
                *x = fields
                    .next()
                    .and_then(|v| v.trim().parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                    .ok_or_else(invalid)?;
            }
            if fields.next().is_some() {
                return Err(invalid());
            }
            Ok(xyz)
        };
        result.push(NativeAoCapsule {
            bone,
            radius,
            points: [point("point0")?, point("point1")?],
        });
    }
    Ok(result)
}

/// Core `materials/dev/aoproxy_splat.vmat_c` (65c9c27e), `g_tTextureAoConeLUT` (4b10c12e).
#[derive(Debug, Serialize, Deserialize)]
pub struct NativeAoLut {
    pub dims: [u32; 3],
    #[serde(with = "crate::fast_serde::bytes")]
    pub red: Vec<u8>,
}

impl Cs2AssetStore {
    pub fn load_native_ao_lut(&self) -> Result<Option<NativeAoLut>> {
        let Some(path) = self.engine_package_path()? else {
            return Ok(None);
        };
        let bytes = VpkArchive::open(path)?
            .read("materials/dev/aoproxy_splat_lut_z000_tga_92d182a0.vtex_c")?;
        let resource = Resource::parse(&bytes)?;
        let header = resource.required(*b"DATA")?.data;
        let payload = &bytes[resource.declared_size()..];
        // One uncompressed mip of BC4 blocks, contiguous Z slices. WebGPU BC4 is 2D only.
        if header.get(20..28) != Some(&[64, 0, 32, 0, 19, 0, 27, 1])
            || header[2] & 0x70 != 0x20
            || payload.len() != 19456
        {
            return Err(model_invalid("unexpected AO cone volume layout"));
        }
        let mut pixels = vec![0; 64 * 32 * 19];
        texture2ddecoder::decode_bc4(payload, 64, 32 * 19, &mut pixels)
            .map_err(|s| SourceAssetError::TextureDecompression(s.into()))?;
        Ok(Some(NativeAoLut {
            dims: [64, 32, 19],
            red: pixels.into_iter().map(|p| p.to_le_bytes()[2]).collect(),
        }))
    }
}
