//! The two inferno snapshots store attribute arrays in a block-compressed SNAP payload.
//! Format reference: Source 2 Viewer 21.2, `ParticleSnapshot` and `BlockCompress`
//! (see ../../licenses/ValveResourceFormat-MIT.txt).

use serde::{Deserialize, Serialize};

use super::FORMAT;
use crate::{Resource, Result, decode_kv3};

const MAX_PARTICLES: usize = 4096;

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub(super) count: usize,
    pub(super) positions: usize,
    pub(super) normals: usize,
    pub(super) radii: usize,
    pub(super) opacity: Option<usize>,
    pub(super) scratch: Option<usize>,
}

impl Snapshot {
    pub(super) fn read(bytes: &[u8], target: &mut Vec<u8>, filler: bool) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let desc = decode_kv3(resource.required(*b"DATA")?.data)?;
        let count = desc.field("num_particles")?.index()?;
        check_count(count)?;
        let size = count * if filler { 36 } else { 28 };
        let data = decompress(resource.required(*b"SNAP")?.data, size)?;
        let attributes = desc.field("attributes")?.array()?;
        let mut append = |name, kind, width| -> Result<usize> {
            let attr = attributes
                .iter()
                .find(|attr| attr.get("name").and_then(|key| key.string().ok()) == Some(name))
                .ok_or_else(|| FORMAT.invalid(format!("missing snapshot attribute {name}")))?;
            let length = count * width * 4;
            if attr.field("type")?.string()? != kind || attr.field("data_size")?.index()? != length
            {
                return Err(FORMAT.invalid(format!("invalid snapshot attribute {name}")));
            }
            let source = FORMAT.view(&data, attr.field("data_offset")?.index()?, length)?;
            let offset = target.len();
            target.extend_from_slice(source);
            Ok(offset)
        };
        Ok(Self {
            count,
            positions: append("position", "float3", 3)?,
            normals: append("normal", "float3", 3)?,
            radii: append("radius", "float", 1)?,
            opacity: filler.then(|| append("opacity", "float", 1)).transpose()?,
            scratch: filler
                .then(|| append("scratch_float", "float", 1))
                .transpose()?,
        })
    }

    pub(super) fn check(&self, data: &[u8], mut end: usize, filler: bool) -> Result<usize> {
        check_count(self.count)?;
        let mut check = |offset, width, valid: fn(f32) -> bool| -> Result<()> {
            let length = self.count * width * 4;
            let values = FORMAT.view(data, offset, length)?;
            if offset != end
                || !values
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|bytes| valid(f32::from_le_bytes(*bytes)))
            {
                return Err(FORMAT.invalid("invalid snapshot attribute values or offset"));
            }
            end += length;
            Ok(())
        };
        check(self.positions, 3, f32::is_finite)?;
        check(self.normals, 3, f32::is_finite)?;
        check(self.radii, 1, |r| r.is_finite() && r >= 0.0)?;
        match (filler, self.opacity, self.scratch) {
            (false, None, None) => (),
            (true, Some(opacity), Some(scratch)) => {
                check(opacity, 1, |v| (0.0..=1.0).contains(&v))?;
                check(scratch, 1, f32::is_finite)?;
            }
            _ => return Err(FORMAT.invalid("unexpected snapshot channels")),
        }
        Ok(end)
    }
}

fn check_count(count: usize) -> Result<()> {
    if !(1..=MAX_PARTICLES).contains(&count) {
        return Err(FORMAT.invalid("invalid snapshot particle count"));
    }
    Ok(())
}

fn take<const N: usize>(src: &mut &[u8]) -> Result<[u8; N]> {
    let (head, tail) = src
        .split_first_chunk::<N>()
        .ok_or_else(|| FORMAT.invalid("truncated SNAP data"))?;
    *src = tail;
    Ok(*head)
}

fn decompress(mut src: &[u8], size: usize) -> Result<Vec<u8>> {
    let header = u32::from_le_bytes(take(&mut src)?);
    if (header & 0x7fff_ffff) as usize != size {
        return Err(FORMAT.invalid("wrong SNAP decompressed size"));
    }
    if header & 0x8000_0000 != 0 {
        if src.len() != size {
            return Err(FORMAT.invalid("wrong raw SNAP length"));
        }
        return Ok(src.to_vec());
    }

    let mut dest = Vec::with_capacity(size);
    while dest.len() < size {
        let mask = u16::from_le_bytes(take(&mut src)?);
        for bit in 0..16 {
            if mask & (1 << bit) == 0 {
                dest.push(take::<1>(&mut src)?[0]);
            } else {
                let token = usize::from(u16::from_le_bytes(take(&mut src)?));
                let distance = (token >> 4) + 1;
                let length = (token & 15) + 3;
                if distance > dest.len() || length > size - dest.len() {
                    return Err(FORMAT.invalid("SNAP back-reference outside output"));
                }
                for _ in 0..length {
                    dest.push(dest[dest.len() - distance]);
                }
            }
            if dest.len() == size {
                break;
            }
        }
    }
    if !src.is_empty() {
        return Err(FORMAT.invalid("trailing compressed SNAP data"));
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_literal_and_overlapping_back_references() {
        assert_eq!(
            decompress(&[7, 0, 0, 0, 4, 0, b'a', b'b', 0x12, 0], 7).unwrap(),
            b"abababa"
        );
        assert_eq!(decompress(&[1, 0, 0, 128, 7], 1).unwrap(), [7]);
        assert!(decompress(&[3, 0, 0, 0, 1, 0, 0, 0], 3).is_err());
        assert!(decompress(&[2, 0, 0, 0, 2, 0, 9, 0, 0], 2).is_err());
        assert!(decompress(&[1, 0, 0, 0, 0, 0], 1).is_err());
        assert!(decompress(&[1, 0, 0, 128, 7, 8], 1).is_err());
    }
}
