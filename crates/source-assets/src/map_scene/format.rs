//! The `VMSC` v1 container, little endian: `"VMSC"`, u32 version, u32 JSON
//! length, u32 CRC32 of everything from byte 16 on, the JSON manifest padded
//! with spaces to a multiple of four bytes, then the binary section. Nothing is
//! compressed, so a browser builds typed arrays straight onto the received
//! buffer. Manifest offsets count from the start of the binary section and are
//! multiples of four.
use serde::{Deserialize, Serialize};

use super::MAP_SCENE_MAX_BYTES;
use crate::{Result, SourceAssetError};

const MAGIC: [u8; 4] = *b"VMSC";
const VERSION: u32 = 1;
const HEADER: usize = 16;
/// Index 65535 restarts a primitive in WebGL2, so it cannot name a vertex.
pub(super) const MAX_BATCH_VERTICES: usize = 65_535;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Manifest {
    pub(super) position: PositionGrid,
    pub(super) textures: Vec<Texture>,
    pub(super) materials: Vec<Material>,
    /// In draw order.
    pub(super) batches: Vec<Batch>,
}

/// One grid for the whole map, so that surfaces lying on each other in different
/// batches are quantised identically: `p = origin + q * step`, in Source units
/// with Z up.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct PositionGrid {
    pub(super) origin: [f32; 3],
    pub(super) step: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Encoding {
    Bc1,
    Bc3,
    Bc7,
    Rgba8,
    /// One linear byte per texel.
    R8,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Texture {
    pub(super) encoding: Encoding,
    /// Largest first, uploaded exactly as listed.
    pub(super) mips: Vec<Mip>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Mip {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) offset: usize,
    pub(super) length: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Alpha {
    Opaque,
    Cutout,
    Blend,
    Additive,
    Multiply,
    Mod2x,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Material {
    /// sRGB base colour; absent means white, the colour coming from the tints.
    pub(super) texture: Option<usize>,
    /// An `r8` texture: where it is zero the tint does not apply.
    pub(super) tint_mask: Option<usize>,
    pub(super) alpha: Alpha,
    /// Zero unless `alpha` is `cutout`.
    pub(super) alpha_cutoff: f32,
    pub(super) opacity: f32,
    pub(super) two_sided: bool,
    pub(super) uv_scale: [f32; 2],
    pub(super) uv_offset: [f32; 2],
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Batch {
    pub(super) material: usize,
    /// Lies on other geometry, so it needs a depth offset.
    pub(super) overlay: bool,
    /// Where overlays cover each other, the higher order lies on top.
    pub(super) order: i32,
    pub(super) vertex_count: usize,
    pub(super) index_count: usize,
    /// `uv = uv_origin + q * uv_step`.
    pub(super) uv_origin: [f32; 2],
    pub(super) uv_step: [f32; 2],
    /// Three u16 per vertex.
    pub(super) positions: usize,
    /// Two u16 per vertex.
    pub(super) uvs: usize,
    /// Four bytes per vertex, sRGB colour and linear alpha; absent when every
    /// vertex is untinted.
    pub(super) tints: Option<usize>,
    /// u16, counter-clockwise front faces.
    pub(super) indices: usize,
}

fn invalid(message: impl std::fmt::Display) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: format!("map scene: {message}"),
    }
}

pub(super) fn too_large(actual: usize, limit: usize) -> SourceAssetError {
    SourceAssetError::LimitExceeded {
        kind: "map scene bytes",
        actual: actual as u64,
        limit: limit as u64,
    }
}

/// Put the header and manifest in front of the binary section.
pub(super) fn container(manifest: &Manifest, mut binary: Vec<u8>, limit: usize) -> Result<Vec<u8>> {
    let mut json = serde_json::to_vec(manifest).map_err(invalid)?;
    json.resize(json.len().next_multiple_of(4), b' ');
    let total = HEADER + json.len() + binary.len();
    if total > limit {
        return Err(too_large(total, limit));
    }
    let json_length = u32::try_from(json.len()).map_err(|_| too_large(total, limit))?;
    let mut prefix = Vec::with_capacity(HEADER + json.len());
    prefix.extend_from_slice(&MAGIC);
    prefix.extend_from_slice(&VERSION.to_le_bytes());
    prefix.extend_from_slice(&json_length.to_le_bytes());
    prefix.extend_from_slice(&[0; 4]);
    prefix.append(&mut json);
    binary.splice(0..0, prefix);
    let crc = crc32fast::hash(&binary[HEADER..]);
    binary[12..HEADER].copy_from_slice(&crc.to_le_bytes());
    Ok(binary)
}

/// Check an artifact read back from disk: container, checksum, that every view
/// lies inside the binary section and that references and indices are in range.
///
/// # Errors
/// Returns [`SourceAssetError::InvalidResource`] or
/// [`SourceAssetError::LimitExceeded`].
pub fn validate_map_scene(bytes: &[u8]) -> Result<()> {
    parse(bytes).map(drop)
}

/// The manifest and binary section of an artifact whose checksum, views and
/// references all hold.
pub(super) fn parse(bytes: &[u8]) -> Result<(Manifest, &[u8])> {
    if bytes.len() > MAP_SCENE_MAX_BYTES {
        return Err(too_large(bytes.len(), MAP_SCENE_MAX_BYTES));
    }
    let header = bytes
        .first_chunk::<HEADER>()
        .ok_or_else(|| invalid("shorter than its header"))?;
    let word = |at: usize| u32::from_le_bytes(std::array::from_fn(|byte| header[at + byte]));
    if header[..4] != MAGIC || word(4) != VERSION {
        return Err(invalid("not a VMSC version 1 artifact"));
    }
    if crc32fast::hash(&bytes[HEADER..]) != word(12) {
        return Err(invalid("checksum mismatch"));
    }
    let json_length = word(8) as usize;
    if !json_length.is_multiple_of(4) || json_length > bytes.len() - HEADER {
        return Err(invalid("manifest length"));
    }
    let (json, binary) = bytes[HEADER..].split_at(json_length);
    let manifest: Manifest = serde_json::from_slice(json).map_err(invalid)?;
    check(&manifest, binary)?;
    Ok((manifest, binary))
}

/// The bytes of one manifest view.
pub(super) fn view(binary: &[u8], offset: usize, length: usize) -> Result<&[u8]> {
    offset
        .checked_add(length)
        .filter(|_| offset.is_multiple_of(4))
        .and_then(|end| binary.get(offset..end))
        .ok_or_else(|| invalid("view outside the binary section or unaligned"))
}

fn check(manifest: &Manifest, binary: &[u8]) -> Result<()> {
    for texture in &manifest.textures {
        if texture.mips.is_empty() {
            return Err(invalid("texture without levels"));
        }
        for mip in &texture.mips {
            view(binary, mip.offset, mip.length)?;
        }
    }
    let texture = |index: usize| {
        manifest
            .textures
            .get(index)
            .ok_or_else(|| invalid("texture reference"))
    };
    for material in &manifest.materials {
        if let Some(index) = material.texture
            && texture(index)?.encoding == Encoding::R8
        {
            return Err(invalid("base colour is a mask"));
        }
        if let Some(index) = material.tint_mask
            && texture(index)?.encoding != Encoding::R8
        {
            return Err(invalid("tint mask is not r8"));
        }
    }
    for batch in &manifest.batches {
        if batch.material >= manifest.materials.len() {
            return Err(invalid("material reference"));
        }
        let vertices = batch.vertex_count;
        if !(1..=MAX_BATCH_VERTICES).contains(&vertices)
            || batch.index_count == 0
            || !batch.index_count.is_multiple_of(3)
            || batch.index_count > binary.len() / 2
        {
            return Err(invalid("batch counts"));
        }
        view(binary, batch.positions, vertices * 6)?;
        view(binary, batch.uvs, vertices * 4)?;
        if let Some(tints) = batch.tints {
            view(binary, tints, vertices * 4)?;
        }
        let indices = view(binary, batch.indices, batch.index_count * 2)?;
        if indices
            .as_chunks::<2>()
            .0
            .iter()
            .any(|&index| usize::from(u16::from_le_bytes(index)) >= vertices)
        {
            return Err(invalid("index outside its batch"));
        }
    }
    Ok(())
}
