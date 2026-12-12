use std::io::{self, ErrorKind, Read};

pub(super) type Point = [f32; 3];

#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        }
    }
}

impl Bounds {
    pub(super) fn extend(&mut self, point: Point) {
        for (axis, value) in point.into_iter().enumerate() {
            self.min[axis] = self.min[axis].min(value);
            self.max[axis] = self.max[axis].max(value);
        }
    }

    pub(super) fn center(self) -> Point {
        std::array::from_fn(|i| self.min[i].midpoint(self.max[i]))
    }
}

fn word(bytes: &mut &[u8]) -> io::Result<u32> {
    let mut value = [0; 4];
    bytes.read_exact(&mut value)?;
    Ok(u32::from_le_bytes(value))
}

// ValveResourceFormat NavMeshFile.ReadPolygons: the installed competitive
// maps use NAV v36, no place directory and an uncompressed KV3 v5 settings
// block. Walkable bounds are foot positions, not the extent of scenery.
pub(super) fn playable(mut data: &[u8]) -> io::Result<Bounds> {
    let invalid = || io::Error::new(ErrorKind::InvalidData, "invalid or unsupported CS2 NAV");
    if word(&mut data)? != 0xfeed_face || word(&mut data)? != 36 {
        return Err(invalid());
    }
    // Subversion, analyzed flag, place count and unnamed flag.
    let (flags, settings) = data.split_first_chunk::<8>().ok_or_else(invalid)?;
    if flags[5..7] != [0, 0] {
        return Err(invalid());
    }
    let (kv, payload) = settings.split_first_chunk::<120>().ok_or_else(invalid)?;
    let header = kv.as_chunks::<4>().0;
    let magic = u32::from_le_bytes(header[0]);
    let compression = u32::from_le_bytes(header[5]);
    let size = u32::from_le_bytes(header[12]);
    let blobs = u32::from_le_bytes(header[14]);
    if magic != 0x4b56_3305 || compression != 0 || blobs != 0 {
        return Err(invalid());
    }
    data = payload.get(size as usize..).ok_or_else(invalid)?;
    let count = word(&mut data)? as usize;
    if !(3..=200_000).contains(&count) {
        return Err(invalid());
    }
    let mut result = Bounds::default();
    for _ in 0..count {
        let mut point = [0.; 3];
        for value in &mut point {
            *value = f32::from_bits(word(&mut data)?);
            if !value.is_finite() || value.abs() > 32_768. {
                return Err(invalid());
            }
        }
        result.extend(point);
    }
    if word(&mut data)? == 0 || (0..3).any(|i| result.min[i] >= result.max[i]) {
        return Err(invalid());
    }
    Ok(result)
}
