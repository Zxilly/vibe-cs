//! CS2 inferno `SNAP` fire template parser.
//!
//! The two inferno snapshots (`fire_edge.vsnap_c` and `fire_filler.vsnap_c`) store
//! particle attribute arrays in a block-compressed `SNAP` payload.
//! Format reference: Source 2 Viewer 21.2, `ParticleSnapshot` and `BlockCompress`.

use serde::{Deserialize, Serialize};

use crate::{Kv3Value, Resource, Result, SourceAssetError, decode_kv3};

const MAX_PARTICLES: usize = 4096;

/// Parsed CS2 `SNAP` fire particle site layout (`fire_edge.vsnap_c` or `fire_filler.vsnap_c`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeFireTemplate {
    /// Particle positions in Source world units relative to the inferno origin.
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub positions: Vec<[f32; 3]>,
    /// Particle surface normals in Source space.
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub normals: Vec<[f32; 3]>,
    /// Particle radii in Source world units.
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub radii: Vec<f32>,
    /// Optional per-particle opacity (`0.0..=1.0`, present on `fire_filler`).
    pub opacity: Option<Vec<f32>>,
    /// Optional per-particle scratch attribute (present on `fire_filler`).
    pub scratch: Option<Vec<f32>>,
}

impl NativeFireTemplate {
    /// Number of particles in this fire template.
    pub fn count(&self) -> usize {
        self.positions.len()
    }
}

pub(crate) fn read_fire_template(bytes: &[u8], filler: bool) -> Result<NativeFireTemplate> {
    let resource = Resource::parse(bytes)?;
    let desc = decode_kv3(resource.required(*b"DATA")?.data)?;
    let snap = resource.required(*b"SNAP")?.data;
    parse_fire_template(&desc, snap, filler)
}

fn parse_fire_template(desc: &Kv3Value, snap: &[u8], filler: bool) -> Result<NativeFireTemplate> {
    let count = desc.field("num_particles")?.index()?;
    check_count(count)?;
    let stride = if filler { 36 } else { 28 };
    let size = count
        .checked_mul(stride)
        .ok_or(SourceAssetError::ArithmeticOverflow("SNAP payload size"))?;
    let data = decompress(snap, size)?;
    let attributes = desc.field("attributes")?.array()?;

    let positions = read_vec3_attribute(attributes, &data, count, "position")?;
    let normals = read_vec3_attribute(attributes, &data, count, "normal")?;
    let radii = read_f32_attribute(attributes, &data, count, "radius", |r| {
        r.is_finite() && r >= 0.0
    })?;
    let (opacity, scratch) = if filler {
        let opacity = read_f32_attribute(attributes, &data, count, "opacity", |v| {
            (0.0..=1.0).contains(&v)
        })?;
        let scratch =
            read_f32_attribute(attributes, &data, count, "scratch_float", f32::is_finite)?;
        (Some(opacity), Some(scratch))
    } else {
        (None, None)
    };

    Ok(NativeFireTemplate {
        positions,
        normals,
        radii,
        opacity,
        scratch,
    })
}

fn attribute_bytes<'a>(
    attributes: &[Kv3Value],
    data: &'a [u8],
    count: usize,
    name: &str,
    kind: &str,
    width: usize,
) -> Result<&'a [u8]> {
    let attr = attributes
        .iter()
        .find(|attr| attr.get("name").and_then(|key| key.string().ok()) == Some(name))
        .ok_or_else(|| invalid_snap(format!("missing snapshot attribute {name}")))?;
    let length = count
        .checked_mul(width * 4)
        .ok_or(SourceAssetError::ArithmeticOverflow("SNAP attribute size"))?;
    if attr.field("type")?.string()? != kind || attr.field("data_size")?.index()? != length {
        return Err(invalid_snap(format!("invalid snapshot attribute {name}")));
    }
    let offset = attr.field("data_offset")?.index()?;
    let end = offset
        .checked_add(length)
        .ok_or(SourceAssetError::ArithmeticOverflow(
            "SNAP attribute offset",
        ))?;
    data.get(offset..end)
        .ok_or_else(|| invalid_snap(format!("snapshot attribute {name} out of bounds")))
}

fn read_vec3_attribute(
    attributes: &[Kv3Value],
    data: &[u8],
    count: usize,
    name: &str,
) -> Result<Vec<[f32; 3]>> {
    let bytes = attribute_bytes(attributes, data, count, name, "float3", 3)?;
    let mut values = Vec::with_capacity(count);
    for chunk in bytes.as_chunks::<12>().0 {
        let x = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let y = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let z = f32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            return Err(invalid_snap(format!(
                "non-finite value in snapshot attribute {name}"
            )));
        }
        values.push([x, y, z]);
    }
    Ok(values)
}

fn read_f32_attribute(
    attributes: &[Kv3Value],
    data: &[u8],
    count: usize,
    name: &str,
    valid: fn(f32) -> bool,
) -> Result<Vec<f32>> {
    let bytes = attribute_bytes(attributes, data, count, name, "float", 1)?;
    let mut values = Vec::with_capacity(count);
    for chunk in bytes.as_chunks::<4>().0 {
        let value = f32::from_le_bytes(*chunk);
        if !valid(value) {
            return Err(invalid_snap(format!(
                "invalid value in snapshot attribute {name}"
            )));
        }
        values.push(value);
    }
    Ok(values)
}

fn check_count(count: usize) -> Result<()> {
    if !(1..=MAX_PARTICLES).contains(&count) {
        return Err(invalid_snap("invalid snapshot particle count"));
    }
    Ok(())
}

fn invalid_snap(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: message.into(),
    }
}

fn take<const N: usize>(src: &mut &[u8]) -> Result<[u8; N]> {
    let (head, tail) = src
        .split_first_chunk::<N>()
        .ok_or_else(|| invalid_snap("truncated SNAP data"))?;
    *src = tail;
    Ok(*head)
}

pub(crate) fn decompress(mut src: &[u8], size: usize) -> Result<Vec<u8>> {
    let header = u32::from_le_bytes(take(&mut src)?);
    if (header & 0x7fff_ffff) as usize != size {
        return Err(invalid_snap("wrong SNAP decompressed size"));
    }
    if header & 0x8000_0000 != 0 {
        if src.len() != size {
            return Err(invalid_snap("wrong raw SNAP length"));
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
                    return Err(invalid_snap("SNAP back-reference outside output"));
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
        return Err(invalid_snap("trailing compressed SNAP data"));
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn kv_attr(name: &str, kind: &str, offset: usize, size: usize) -> Kv3Value {
        let mut map = BTreeMap::new();
        map.insert("name".to_owned(), Kv3Value::String(name.to_owned()));
        map.insert("type".to_owned(), Kv3Value::String(kind.to_owned()));
        map.insert(
            "data_offset".to_owned(),
            Kv3Value::Integer(i64::try_from(offset).unwrap()),
        );
        map.insert(
            "data_size".to_owned(),
            Kv3Value::Integer(i64::try_from(size).unwrap()),
        );
        Kv3Value::Object(map)
    }

    fn kv_desc(count: usize, filler: bool) -> Kv3Value {
        let pos_len = count * 12;
        let norm_len = count * 12;
        let rad_len = count * 4;
        let mut attrs = vec![
            kv_attr("position", "float3", 0, pos_len),
            kv_attr("normal", "float3", pos_len, norm_len),
            kv_attr("radius", "float", pos_len + norm_len, rad_len),
        ];
        if filler {
            let op_off = pos_len + norm_len + rad_len;
            attrs.push(kv_attr("opacity", "float", op_off, rad_len));
            attrs.push(kv_attr("scratch_float", "float", op_off + rad_len, rad_len));
        }
        let mut root = BTreeMap::new();
        root.insert(
            "num_particles".to_owned(),
            Kv3Value::Integer(i64::try_from(count).unwrap()),
        );
        root.insert("attributes".to_owned(), Kv3Value::Array(attrs));
        Kv3Value::Object(root)
    }

    fn raw_snap(floats: &[f32]) -> Vec<u8> {
        let payload_len = u32::try_from(floats.len() * 4).unwrap();
        let mut out = Vec::with_capacity(4 + payload_len as usize);
        out.extend_from_slice(&(payload_len | 0x8000_0000).to_le_bytes());
        for value in floats {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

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

    #[test]
    fn parses_edge_and_filler_fire_templates() {
        let edge_desc = kv_desc(2, false);
        let edge_snap = raw_snap(&[
            1.0, 2.0, 3.0, -4.0, 5.0, 6.0, // positions
            0.0, 0.0, 1.0, 0.0, 1.0, 0.0, // normals
            12.5, 18.0, // radii
        ]);
        let edge = parse_fire_template(&edge_desc, &edge_snap, false).unwrap();
        assert_eq!(edge.count(), 2);
        assert_eq!(edge.positions, vec![[1.0, 2.0, 3.0], [-4.0, 5.0, 6.0]]);
        assert_eq!(edge.normals, vec![[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]);
        assert_eq!(edge.radii, vec![12.5, 18.0]);
        assert!(edge.opacity.is_none());
        assert!(edge.scratch.is_none());

        let filler_desc = kv_desc(1, true);
        let filler_snap = raw_snap(&[
            10.0, -2.0, 0.5, // position
            0.0, 0.0, 1.0,  // normal
            24.0, // radius
            0.75, // opacity
            3.5,  // scratch_float
        ]);
        let filler = parse_fire_template(&filler_desc, &filler_snap, true).unwrap();
        assert_eq!(filler.count(), 1);
        assert_eq!(filler.opacity.as_deref(), Some(&[0.75][..]));
        assert_eq!(filler.scratch.as_deref(), Some(&[3.5][..]));
    }

    #[test]
    fn rejects_invalid_snapshot_attribute_values() {
        let filler_desc = kv_desc(1, true);
        let bad_opacity = raw_snap(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 5.0, 1.5, 0.0]);
        assert!(parse_fire_template(&filler_desc, &bad_opacity, true).is_err());

        let bad_radius = raw_snap(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0, -1.0, 0.5, 0.0]);
        assert!(parse_fire_template(&filler_desc, &bad_radius, true).is_err());

        let bad_nan = raw_snap(&[f32::NAN, 0.0, 0.0, 0.0, 0.0, 1.0, 5.0, 0.5, 0.0]);
        assert!(parse_fire_template(&filler_desc, &bad_nan, true).is_err());
    }
}
