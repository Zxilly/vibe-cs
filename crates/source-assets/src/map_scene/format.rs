//! The `VMSC` v8 container, little endian: `"VMSC"`, u32 version, u32 JSON
//! length, u32 CRC32 of everything from byte 16 on, the JSON manifest padded
//! with spaces to a multiple of four bytes, then the binary section. Nothing is
//! compressed, so a browser builds typed arrays straight onto the received
//! buffer. Manifest offsets count from the start of the binary section and are
//! multiples of four. A member that does not apply is written as `null`, never
//! left out.
use serde::{Deserialize, Serialize};

use super::{
    MAP_SCENE_MAX_BYTES,
    backdrop::{self, Backdrop, Cube},
    fog::{self, Fog},
    geometry::{self, Batch, PositionGrid},
    lighting::{self, Lighting},
    material::{self, Material},
    post::{self, LutView, Post},
    sky::{self, Sky},
    texture::{self, Texture},
    water,
};
use crate::{Result, SourceAssetError};

const MAGIC: [u8; 4] = *b"VMSC";
const VERSION: u32 = 8;
const HEADER: usize = 16;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Manifest {
    /// The grid of `batches`.
    pub(super) position: PositionGrid,
    /// Shared by the map's and the sky's materials.
    pub(super) textures: Vec<Texture>,
    pub(super) materials: Vec<Material>,
    /// In draw order.
    pub(super) batches: Vec<Batch>,
    pub(super) lighting: Lighting<usize>,
    pub(super) post: Post<LutView>,
    pub(super) sky: Option<Sky>,
    /// The cubes of the 2D sky, the cubemap fog and the environment maps water reflects; each
    /// names its cube by index.
    pub(super) cubes: Vec<Cube>,
    pub(super) backdrop: Option<Backdrop>,
    pub(super) fog: Fog,
}

pub(super) fn invalid(message: impl std::fmt::Display) -> SourceAssetError {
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
    // Grow by exactly the prefix if the reserved room ran out, rather than
    // doubling a buffer of hundreds of MiB.
    binary.reserve_exact(prefix.len());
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
        return Err(invalid(format!("not a VMSC version {VERSION} artifact")));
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

/// Whether a manifest can be drawn from its binary section: every view inside
/// it, every reference in range and of a kind its slot takes, and each batch lit
/// in exactly the way its material and the scene's lighting call for.
fn check(manifest: &Manifest, binary: &[u8]) -> Result<()> {
    geometry::check_grid(manifest.position)?;
    texture::check_levels(&manifest.textures, binary)?;
    let lightmapped = lighting::check_lighting(manifest)?;
    post::check(&manifest.post, binary)?;
    for material in &manifest.materials {
        material::check(material, &manifest.textures)?;
    }
    for batch in &manifest.batches {
        geometry::check_batch(manifest, batch, binary, lightmapped)?;
    }
    if let Some(sky) = &manifest.sky {
        sky::check(manifest, sky, binary)?;
    }
    backdrop::check_cubes(&manifest.cubes, binary)?;
    if let Some(backdrop) = &manifest.backdrop {
        backdrop::check(backdrop, &manifest.cubes)?;
    }
    fog::check(&manifest.fog, &manifest.cubes)?;
    water::check_captures(&manifest.materials, &manifest.cubes)?;
    Ok(())
}
