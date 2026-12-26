use crate::Result;
use vibe_cs_source_assets::{Encoding, NativeTexture};

/// Decode the highest available detail within the requested budget.
pub(super) fn decode_texture_rgba(
    texture: &NativeTexture,
    edge: u32,
) -> Result<(u32, u32, Vec<u8>)> {
    let mip = texture
        .mips
        .iter()
        .find(|m| m.width.max(m.height) <= edge)
        .or_else(|| texture.mips.last())
        .ok_or("texture has no mips")?;
    let width = mip.width as usize;
    let height = mip.height as usize;
    if width == 0 || height == 0 {
        return Err("empty texture dimensions".into());
    }
    let rgba = match texture.encoding {
        Encoding::Rgba8 => {
            if mip.data.len() < width * height * 4 {
                return Err("truncated Rgba8 texture".into());
            }
            mip.data[..width * height * 4].to_vec()
        }
        Encoding::R8 => {
            if mip.data.len() < width * height {
                return Err("truncated R8 texture".into());
            }
            mip.data[..width * height]
                .iter()
                .flat_map(|&v| [v, v, v, 255])
                .collect()
        }
        Encoding::Bc1 | Encoding::Bc3 | Encoding::Bc4 | Encoding::Bc5 | Encoding::Bc7 => {
            let mut bgra = vec![0_u32; width * height];
            let decoder = match texture.encoding {
                Encoding::Bc1 => texture2ddecoder::decode_bc1,
                Encoding::Bc3 => texture2ddecoder::decode_bc3,
                Encoding::Bc4 => texture2ddecoder::decode_bc4,
                Encoding::Bc5 => texture2ddecoder::decode_bc5,
                Encoding::Bc7 => texture2ddecoder::decode_bc7,
                _ => unreachable!(),
            };
            decoder(&mip.data, width, height, &mut bgra)?;
            let mut out = Vec::with_capacity(width * height * 4);
            for pixel in bgra {
                let [b, g, r, a] = pixel.to_le_bytes();
                out.extend_from_slice(&[r, g, b, a]);
            }
            out
        }
        Encoding::Bc6h => return Err("unsupported HDR BC6H albedo texture".into()),
    };
    Ok((mip.width, mip.height, rgba))
}
