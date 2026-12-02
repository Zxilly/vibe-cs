//! The container every artifact the preview loads is framed in, little
//! endian: four magic bytes, u32 version, u32 JSON length, u32 CRC32 of
//! everything from byte 16 on, the JSON manifest padded with spaces to a
//! multiple of four bytes, then the binary section. Nothing is compressed, so a
//! browser builds typed arrays straight onto the received buffer. Manifest
//! offsets count from the start of the binary section and are multiples of
//! four. A member that does not apply is written as `null`, never left out.
//!
//! Textures are members of the same shape in every kind: an encoding and its
//! levels, largest first.
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Result, SourceAssetError, VtexEncoding};

const HEADER: usize = 16;

/// One kind of artifact.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Format {
    pub(crate) magic: [u8; 4],
    pub(crate) version: u32,
    /// Most bytes an artifact of this kind may have.
    pub(crate) limit: usize,
    /// Names the kind in error messages, such as `"map scene"`.
    pub(crate) label: &'static str,
    /// Names the kind's size in [`SourceAssetError::LimitExceeded`].
    pub(crate) bytes_label: &'static str,
}

impl Format {
    pub(crate) fn invalid(&self, message: impl std::fmt::Display) -> SourceAssetError {
        SourceAssetError::InvalidResource {
            offset: 0,
            message: format!("{}: {message}", self.label),
        }
    }

    pub(crate) fn too_large(&self, actual: usize, limit: usize) -> SourceAssetError {
        SourceAssetError::LimitExceeded {
            kind: self.bytes_label,
            actual: actual as u64,
            limit: limit as u64,
        }
    }

    /// Put the header and manifest in front of the binary section, which may
    /// hold at most `limit` bytes with them.
    pub(crate) fn seal(
        &self,
        manifest: &impl Serialize,
        mut binary: Vec<u8>,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let mut json = serde_json::to_vec(manifest).map_err(|error| self.invalid(error))?;
        json.resize(json.len().next_multiple_of(4), b' ');
        let total = HEADER + json.len() + binary.len();
        if total > limit {
            return Err(self.too_large(total, limit));
        }
        let json_length = u32::try_from(json.len()).map_err(|_| self.too_large(total, limit))?;
        let mut prefix = Vec::with_capacity(HEADER + json.len());
        prefix.extend_from_slice(&self.magic);
        prefix.extend_from_slice(&self.version.to_le_bytes());
        prefix.extend_from_slice(&json_length.to_le_bytes());
        prefix.extend_from_slice(&[0; 4]);
        prefix.append(&mut json);
        binary.splice(0..0, prefix);
        let crc = crc32fast::hash(&binary[HEADER..]);
        binary[12..HEADER].copy_from_slice(&crc.to_le_bytes());
        Ok(binary)
    }

    /// The manifest and binary section of an artifact whose framing and
    /// checksum hold. The views the manifest names are not checked here.
    pub(crate) fn open<'a, T: DeserializeOwned>(&self, bytes: &'a [u8]) -> Result<(T, &'a [u8])> {
        if bytes.len() > self.limit {
            return Err(self.too_large(bytes.len(), self.limit));
        }
        let header = bytes
            .first_chunk::<HEADER>()
            .ok_or_else(|| self.invalid("shorter than its header"))?;
        let word = |at: usize| u32::from_le_bytes(std::array::from_fn(|byte| header[at + byte]));
        if header[..4] != self.magic || word(4) != self.version {
            return Err(self.invalid(format!(
                "not a {} version {} artifact",
                String::from_utf8_lossy(&self.magic),
                self.version
            )));
        }
        if crc32fast::hash(&bytes[HEADER..]) != word(12) {
            return Err(self.invalid("checksum mismatch"));
        }
        let json_length = word(8) as usize;
        if !json_length.is_multiple_of(4) || json_length > bytes.len() - HEADER {
            return Err(self.invalid("manifest length"));
        }
        let (json, binary) = bytes[HEADER..].split_at(json_length);
        let manifest = serde_json::from_slice(json).map_err(|error| self.invalid(error))?;
        Ok((manifest, binary))
    }

    /// The bytes of one manifest view.
    pub(crate) fn view<'a>(
        &self,
        binary: &'a [u8],
        offset: usize,
        length: usize,
    ) -> Result<&'a [u8]> {
        offset
            .checked_add(length)
            .filter(|_| offset.is_multiple_of(4))
            .and_then(|end| binary.get(offset..end))
            .ok_or_else(|| self.invalid("view outside the binary section or unaligned"))
    }
}

/// A binary section being written: each view starts on a multiple of four.
#[derive(Debug)]
pub(crate) struct Section {
    pub(crate) bytes: Vec<u8>,
    limit: usize,
    format: Format,
}

impl Section {
    pub(crate) fn new(format: Format, capacity: usize, limit: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity.min(limit)),
            limit,
            format,
        }
    }

    /// Append one view, keeping the next one aligned.
    pub(crate) fn view(&mut self, bytes: impl IntoIterator<Item = u8>) -> Result<usize> {
        let offset = self.bytes.len();
        self.bytes.extend(bytes);
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        if self.bytes.len() > self.limit {
            return Err(self.format.too_large(self.bytes.len(), self.limit));
        }
        Ok(offset)
    }

    /// Append a view of little endian floats.
    pub(crate) fn floats(&mut self, values: impl IntoIterator<Item = f32>) -> Result<usize> {
        self.view(values.into_iter().flat_map(f32::to_le_bytes))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Encoding {
    Bc1,
    Bc3,
    Bc7,
    Rgba8,
    /// One linear byte per texel.
    R8,
    /// One linear channel in blocks; lightmap shadows only.
    Bc4,
    /// Two linear channels in blocks, used by VSKM materials.
    Bc5,
    /// Unsigned HDR, used by lightmap irradiance and particle sprites.
    Bc6h,
}

impl Encoding {
    /// Whether a material can name a texture of this encoding as a colour.
    pub(crate) const fn is_colour(self) -> bool {
        matches!(self, Self::Bc1 | Self::Bc3 | Self::Bc7 | Self::Rgba8)
    }

    pub(crate) const fn of_vtex(encoding: VtexEncoding) -> Self {
        match encoding {
            VtexEncoding::Bc1 => Self::Bc1,
            VtexEncoding::Bc3 => Self::Bc3,
            VtexEncoding::Bc5 => Self::Bc5,
            VtexEncoding::Bc7 => Self::Bc7,
            VtexEncoding::Rgba8 => Self::Rgba8,
        }
    }

    /// Bytes of one level of this size.
    pub(crate) fn level_bytes(self, width: u32, height: u32) -> usize {
        let (width, height) = (width as usize, height as usize);
        let blocks = width.div_ceil(4) * height.div_ceil(4);
        match self {
            Self::R8 => width * height,
            Self::Rgba8 => width * height * 4,
            Self::Bc1 | Self::Bc4 => blocks * 8,
            Self::Bc3 | Self::Bc5 | Self::Bc7 | Self::Bc6h => blocks * 16,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Texture {
    pub(crate) encoding: Encoding,
    /// Largest first, uploaded exactly as listed.
    pub(crate) mips: Vec<Mip>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Mip {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) offset: usize,
    pub(crate) length: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: Format = Format {
        magic: *b"TEST",
        version: 3,
        limit: 1024,
        label: "test artifact",
        bytes_label: "test artifact bytes",
    };

    #[test]
    fn seals_and_opens_a_container() {
        let mut section = Section::new(FORMAT, 0, FORMAT.limit);
        let at = section.view([1, 2, 3]).expect("view");
        let floats = section.floats([1.5]).expect("floats");
        assert_eq!((at, floats), (0, 4));
        let bytes = FORMAT
            .seal(&serde_json::json!({"a": null}), section.bytes, FORMAT.limit)
            .expect("seal");
        assert_eq!(&bytes[..4], b"TEST");
        let (manifest, binary): (serde_json::Value, _) = FORMAT.open(&bytes).expect("open");
        assert_eq!(manifest, serde_json::json!({"a": null}));
        assert_eq!(
            FORMAT.view(binary, 4, 4).expect("view"),
            1.5_f32.to_le_bytes()
        );
        assert!(FORMAT.view(binary, 2, 2).is_err());
        assert!(FORMAT.view(binary, 4, 8).is_err());

        let mut damaged = bytes.clone();
        *damaged.last_mut().expect("bytes") ^= 1;
        assert!(FORMAT.open::<serde_json::Value>(&damaged).is_err());
        let mut other = bytes;
        other[4] = 2;
        let error = FORMAT
            .open::<serde_json::Value>(&other)
            .expect_err("version");
        assert!(
            error.to_string().contains("not a TEST version 3 artifact"),
            "{error}"
        );
    }

    #[test]
    fn refuses_what_exceeds_the_limit() {
        let mut section = Section::new(FORMAT, 0, 8);
        assert!(section.view([0; 12]).is_err());
        let too_large = FORMAT.seal(&(), vec![0; 1024], FORMAT.limit);
        assert!(matches!(
            too_large,
            Err(SourceAssetError::LimitExceeded {
                kind: "test artifact bytes",
                ..
            })
        ));
    }

    #[test]
    fn sizes_levels() {
        assert_eq!(Encoding::Bc1.level_bytes(2, 2), 8);
        assert_eq!(Encoding::Bc7.level_bytes(8, 4), 32);
        assert_eq!(Encoding::Rgba8.level_bytes(3, 1), 12);
        assert_eq!(Encoding::R8.level_bytes(3, 3), 9);
    }
}
