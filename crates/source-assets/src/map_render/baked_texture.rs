//! Stored block levels of the two baked array shapes used by map shading.
//! Source VTEX stores levels smallest first, with optional per-level LZ4.
use super::lighting::unusable;
use crate::{Resource, Result};

pub(super) struct BakedTexture<'a> {
    pub(super) width: u16,
    pub(super) height: u16,
    pub(super) slices: u16,
    pub(super) levels: u8,
    payload: &'a [u8],
    sizes: Vec<(usize, usize)>,
}

pub(super) enum Shape {
    Directional,
    Reflections,
}

impl<'a> BakedTexture<'a> {
    pub(super) fn read(bytes: &'a [u8], shape: Shape) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let data = resource.required(*b"DATA")?.data;
        let invalid = || unusable("invalid baked VTEX layout");
        let u16_at = |at| le::<2>(data, at).map(u16::from_le_bytes);
        let u32_at = |at| le::<4>(data, at).map(|bytes| u32::from_le_bytes(bytes) as usize);
        let (required_flags, format, face_count, block_bytes, max_edge, max_slices) = match shape {
            Shape::Directional => (0x40, 1, 1, 8, 8192, 1),
            Shape::Reflections => (0x50, 19, 6, 16, 512, super::reflections::MAX_SLICES),
        };
        let flags = u16_at(2)?;
        let width = u16_at(20)?;
        let height = u16_at(22)?;
        let slices = u16_at(24)?;
        let [stored_format, levels] = le(data, 26)?;
        if u16_at(0)? != 1
            || flags & 0x70 != required_flags
            || stored_format != format
            || !(1..=max_edge).contains(&width)
            || !(1..=max_edge).contains(&height)
            || !(1..=max_slices).contains(&slices)
            || !(1..=14).contains(&levels)
        {
            return Err(invalid());
        }
        let table = 32 + u32_at(32)?;
        let count = u32_at(36)?;
        if count > 64 {
            return Err(invalid());
        }
        let mut stored = None;
        for index in 0..count {
            let entry = table + index * 12;
            if u32_at(entry)? != 4 {
                continue;
            }
            let at = entry + 4 + u32_at(entry + 4)?;
            let method = u32_at(at)?;
            if stored.is_some() || method > 1 || u32_at(at + 8)? != usize::from(levels) {
                return Err(invalid());
            }
            let first = at + 4 + u32_at(at + 4)?;
            let sizes = (0..usize::from(levels))
                .map(|level| u32_at(first + level * 4))
                .collect::<Result<Vec<_>>>()?;
            stored = Some((method, sizes));
        }
        let sizes = (0..levels)
            .map(|level| {
                let x = usize::from((width >> level).max(1)).div_ceil(4);
                let y = usize::from((height >> level).max(1)).div_ceil(4);
                let expanded = x * y * usize::from(slices) * face_count * block_bytes;
                let disk = stored.as_ref().map_or(expanded, |(method, lengths)| {
                    if *method == 1 {
                        lengths[usize::from(level)].min(expanded)
                    } else {
                        expanded
                    }
                });
                if disk == 0 {
                    Err(invalid())
                } else {
                    Ok((disk, expanded))
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let payload = bytes.get(resource.declared_size()..).ok_or_else(invalid)?;
        if sizes.iter().map(|&(disk, _)| disk).sum::<usize>() != payload.len() {
            return Err(invalid());
        }
        Ok(Self {
            width,
            height,
            slices,
            levels,
            payload,
            sizes,
        })
    }

    pub(super) fn level(&self, level: u8) -> Result<Vec<u8>> {
        let level = usize::from(level);
        let (disk, expanded) = self.sizes[level];
        let offset = self.sizes[level + 1..]
            .iter()
            .map(|&(disk, _)| disk)
            .sum::<usize>();
        let stored = &self.payload[offset..offset + disk];
        if disk == expanded {
            Ok(stored.to_vec())
        } else {
            let decoded = lz4_flex::block::decompress(stored, expanded)
                .map_err(|error| unusable(format!("baked VTEX mip LZ4: {error}")))?;
            if decoded.len() == expanded {
                Ok(decoded)
            } else {
                Err(unusable("baked VTEX mip size"))
            }
        }
    }
}

fn le<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N]> {
    bytes
        .get(at..at + N)
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| unusable("truncated baked VTEX header"))
}
