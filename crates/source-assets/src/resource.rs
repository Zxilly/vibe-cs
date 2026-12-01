//! Bounded reader for the block container of compiled Source 2 resources.
//!
//! Format reference: `ValveResourceFormat` `Resource.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../licenses/ValveResourceFormat-MIT.txt.
//!
//! The header is a u32 declared size, u16 header version, u16 resource version,
//! u32 block directory offset relative to its own field, and u32 block count.
//! Each directory entry is a four-character kind, a u32 offset relative to that
//! field, and a u32 size. Bytes after the declared size (compiled texture mips)
//! belong to no block.
use crate::{Result, SourceAssetError};

const HEADER_VERSION: u16 = 12;
const HEADER_LENGTH: usize = 16;
const ENTRY_LENGTH: usize = 12;
// The largest model in the shipped competitive maps has 41 blocks.
const MAX_BLOCKS: usize = 64;

#[derive(Debug, Clone, Copy)]
pub(crate) struct ResourceBlock<'a> {
    pub(crate) kind: [u8; 4],
    /// Byte offset of `data` within the whole resource.
    pub(crate) offset: usize,
    pub(crate) data: &'a [u8],
}

#[derive(Debug)]
pub(crate) struct Resource<'a> {
    declared_size: usize,
    blocks: Vec<ResourceBlock<'a>>,
}

fn invalid(offset: usize, message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset,
        message: message.into(),
    }
}

fn number<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N]> {
    bytes
        .get(offset..)
        .and_then(|tail| tail.first_chunk::<N>())
        .copied()
        .ok_or_else(|| invalid(offset, "truncated header or block directory"))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<usize> {
    usize::try_from(u32::from_le_bytes(number(bytes, offset)?))
        .map_err(|_| invalid(offset, "32-bit value is not representable"))
}

fn add(left: usize, right: usize) -> Result<usize> {
    left.checked_add(right)
        .ok_or(SourceAssetError::ArithmeticOverflow("resource offset"))
}

impl<'a> Resource<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self> {
        Self::parse_with_block_limit(bytes, MAX_BLOCKS)
    }

    /// Validate the whole directory up front, so every block handed out is a
    /// slice inside the declared resource and clear of the directory itself.
    pub(crate) fn parse_with_block_limit(bytes: &'a [u8], max_blocks: usize) -> Result<Self> {
        let declared_size = u32_at(bytes, 0)?;
        if declared_size < HEADER_LENGTH || declared_size > bytes.len() {
            return Err(invalid(
                0,
                format!(
                    "declared resource length {declared_size} is outside the {} byte input",
                    bytes.len()
                ),
            ));
        }
        if u16::from_le_bytes(number(bytes, 4)?) != HEADER_VERSION {
            return Err(invalid(4, "unsupported resource header version"));
        }
        let relative = u32_at(bytes, 8)?;
        if relative < 8 {
            return Err(invalid(8, "block directory overlaps the resource header"));
        }
        let count = u32_at(bytes, 12)?;
        if count > max_blocks {
            return Err(SourceAssetError::LimitExceeded {
                kind: "resource block count",
                actual: count as u64,
                limit: max_blocks as u64,
            });
        }
        let directory = add(8, relative)?;
        // `count` is bounded by `max_blocks`, but that limit is caller chosen.
        let directory_end = count
            .checked_mul(ENTRY_LENGTH)
            .and_then(|length| directory.checked_add(length))
            .ok_or(SourceAssetError::ArithmeticOverflow("resource directory"))?;
        let declared = &bytes[..declared_size];
        if directory_end > declared_size {
            return Err(invalid(directory, "block directory exceeds the resource"));
        }
        let blocks = (directory..directory_end)
            .step_by(ENTRY_LENGTH)
            .map(|entry| {
                let field = entry + 4;
                let offset = add(field, u32_at(declared, field)?)?;
                let end = add(offset, u32_at(declared, entry + 8)?)?;
                if offset < directory_end {
                    return Err(invalid(entry, "resource block overlaps the directory"));
                }
                Ok(ResourceBlock {
                    kind: number(declared, entry)?,
                    offset,
                    data: declared
                        .get(offset..end)
                        .ok_or_else(|| invalid(entry, "resource block is outside the resource"))?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            declared_size,
            blocks,
        })
    }

    /// Length covered by the header and blocks; anything later is payload.
    pub(crate) const fn declared_size(&self) -> usize {
        self.declared_size
    }

    /// The block a resource's own metadata refers to by index.
    pub(crate) fn block(&self, index: usize) -> Result<&'a [u8]> {
        self.blocks
            .get(index)
            .map(|block| block.data)
            .ok_or_else(|| invalid(0, format!("block index {index} is outside the directory")))
    }

    /// Blocks of one kind in resource order.
    pub(crate) fn matching(&self, kind: [u8; 4]) -> impl Iterator<Item = ResourceBlock<'a>> + '_ {
        self.blocks
            .iter()
            .copied()
            .filter(move |block| block.kind == kind)
    }

    /// The only block of `kind`, if any. Repeated kinds such as `MVTX` must be
    /// addressed by index instead.
    pub(crate) fn unique(&self, kind: [u8; 4]) -> Result<Option<ResourceBlock<'a>>> {
        let mut matching = self.matching(kind);
        let first = matching.next();
        if let Some(second) = matching.next() {
            return Err(invalid(
                second.offset,
                format!("duplicate {} block", String::from_utf8_lossy(&kind)),
            ));
        }
        Ok(first)
    }

    pub(crate) fn required(&self, kind: [u8; 4]) -> Result<ResourceBlock<'a>> {
        self.unique(kind)?.ok_or_else(|| {
            invalid(
                0,
                format!("missing {} block", String::from_utf8_lossy(&kind)),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resource(blocks: &[(&[u8; 4], &[u8])], payload: &[u8]) -> Vec<u8> {
        let mut offset = HEADER_LENGTH + blocks.len() * ENTRY_LENGTH;
        let size = offset + blocks.iter().map(|(_, data)| data.len()).sum::<usize>();
        let mut bytes = u32::try_from(size).unwrap().to_le_bytes().to_vec();
        bytes.extend([12, 0, 1, 0]);
        bytes.extend(8_u32.to_le_bytes());
        bytes.extend(u32::try_from(blocks.len()).unwrap().to_le_bytes());
        for (index, (kind, data)) in blocks.iter().enumerate() {
            bytes.extend(*kind);
            let field = HEADER_LENGTH + index * ENTRY_LENGTH + 4;
            bytes.extend(u32::try_from(offset - field).unwrap().to_le_bytes());
            bytes.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
            offset += data.len();
        }
        for (_, data) in blocks {
            bytes.extend(*data);
        }
        bytes.extend(payload);
        bytes
    }

    #[test]
    fn exposes_blocks_by_index_and_kind_and_leaves_payload_outside() {
        let bytes = resource(
            &[(b"MVTX", b"one"), (b"DATA", b"data"), (b"MVTX", b"two")],
            b"mips",
        );
        let parsed = Resource::parse(&bytes).unwrap();
        assert_eq!(parsed.blocks.len(), 3);
        assert_eq!(parsed.block(2).unwrap(), b"two");
        assert_eq!(parsed.required(*b"DATA").unwrap().data, b"data");
        assert_eq!(&bytes[parsed.declared_size()..], b"mips");
        assert!(parsed.unique(*b"MDAT").unwrap().is_none());
        assert!(parsed.required(*b"MDAT").is_err());
        assert!(parsed.unique(*b"MVTX").is_err());
        assert!(parsed.block(3).is_err());
    }

    #[test]
    fn rejects_truncation_and_directories_that_lie() {
        let bytes = resource(&[(b"DATA", b"data")], &[]);
        for length in 0..bytes.len() {
            assert!(
                Resource::parse(&bytes[..length]).is_err(),
                "prefix {length}"
            );
        }
        // Declared size, header version, directory offset, count, block offset
        // into the directory, block offset past the end, and block size.
        for (offset, value) in [
            (0, 8),
            (4, 11),
            (8, 4),
            (8, u32::MAX),
            (12, 2),
            (20, 0),
            (20, u32::MAX),
            (24, 5),
        ] {
            let mut corrupt = bytes.clone();
            corrupt[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(Resource::parse(&corrupt).is_err(), "offset {offset}");
        }
        assert!(matches!(
            Resource::parse_with_block_limit(&bytes, 0),
            Err(SourceAssetError::LimitExceeded {
                kind: "resource block count",
                ..
            })
        ));
    }
}
