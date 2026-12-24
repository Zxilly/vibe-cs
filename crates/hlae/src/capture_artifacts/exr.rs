//! HLAE's `OpenExrOutput.cpp` writes a single FLOAT Z channel in scan line
//! order, either uncompressed (`depthF`) or ZIP compressed (`depthFZIP`).
//! Inspect the layout without decoding the depth plane.

use std::{
    collections::BTreeMap,
    fs,
    io::{Read as _, Seek as _, SeekFrom},
    path::Path,
};

use super::{HlaeCaptureArtifactError, invalid, snapshot::is_link};

pub(super) const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAGIC: [u8; 4] = [0x76, 0x2f, 0x31, 0x01];

struct DepthLayout {
    header_bytes: usize,
    rows_per_block: usize,
    decreasing_y: bool,
    min_y: i32,
}

pub(super) fn validate_exr_file(
    path: &Path,
    expected_width: u32,
    expected_height: u32,
) -> Result<(), HlaeCaptureArtifactError> {
    let metadata = fs::symlink_metadata(path)?;
    if is_link(&metadata) || !metadata.is_file() {
        return invalid("HLAE EXR frame must be a regular non-link file");
    }
    let mut file = fs::File::open(path)?;
    let file_bytes = file.metadata()?.len();
    if !(8..=MAX_FILE_BYTES).contains(&file_bytes) {
        return invalid(format!(
            "HLAE EXR frame has an invalid size: {}",
            path.display()
        ));
    }
    // Only the attribute list and its terminator must fit in this prefix.
    let mut prefix = Vec::with_capacity(MAX_HEADER_BYTES);
    file.by_ref()
        .take(MAX_HEADER_BYTES as u64)
        .read_to_end(&mut prefix)?;
    let layout = parse_header(&prefix, expected_width, expected_height)?;

    // The offset table follows the header and has a separate, dimension-based
    // bound. Reuse the bytes already read, even if the table straddles 64 KiB.
    let height = expected_height as usize;
    let blocks = height.div_ceil(layout.rows_per_block);
    let table_end = layout.header_bytes + blocks * 8;
    if table_end as u64 > file_bytes {
        return invalid("HLAE EXR scan line offset table is truncated");
    }
    if table_end > prefix.len() {
        let start = prefix.len();
        prefix.resize(table_end, 0);
        file.read_exact(&mut prefix[start..])?;
    }

    // Entries are indexed by increasing Y even when the blocks are written
    // bottom-up. Walk back from EOF to check each block's extent.
    let table = &prefix[layout.header_bytes..table_end];
    let mut end = file_bytes;
    for step in 0..blocks {
        let index = if layout.decreasing_y {
            step
        } else {
            blocks - 1 - step
        };
        let start = u64::from_le_bytes(table[index * 8..][..8].try_into().unwrap());
        let row = index * layout.rows_per_block;
        let rows = layout.rows_per_block.min(height - row);
        let raw_bytes = rows as u64 * u64::from(expected_width) * 4;
        if start < table_end as u64 || start >= end || end - start <= 8 {
            return invalid("HLAE EXR scan line offset is invalid");
        }
        let payload_bytes = end - start - 8;
        if payload_bytes > raw_bytes || (layout.rows_per_block == 1 && payload_bytes != raw_bytes) {
            return invalid("HLAE EXR scan line size disagrees with its dimensions");
        }
        // Compressed length cannot be inferred from dimensions. Check the
        // final block's declared size to detect even a one-byte short write.
        if step == 0 && layout.rows_per_block > 1 {
            let mut block = [0; 8];
            file.seek(SeekFrom::Start(start))?;
            file.read_exact(&mut block)?;
            let y = i32::from_le_bytes(block[..4].try_into().unwrap());
            let size = u32::from_le_bytes(block[4..].try_into().unwrap());
            if usize::try_from(i64::from(y) - i64::from(layout.min_y)) != Ok(row)
                || u64::from(size) != payload_bytes
            {
                return invalid("HLAE EXR final scan line block is incomplete");
            }
        }
        end = start;
    }
    if end != table_end as u64 {
        return invalid("HLAE EXR first block does not follow the offset table");
    }
    Ok(())
}

fn parse_header(
    bytes: &[u8],
    width: u32,
    height: u32,
) -> Result<DepthLayout, HlaeCaptureArtifactError> {
    let Some((preamble, mut rest)) = bytes.split_first_chunk::<8>() else {
        return invalid("HLAE EXR header is truncated");
    };
    if preamble[..4] != MAGIC {
        return invalid("HLAE EXR frame has an invalid magic");
    }
    // Version 2, single part, scan lines, optional long attribute names.
    let max_name = match preamble[4..] {
        [2, 0, 0, 0] => 31,
        [2, 4, 0, 0] => 255,
        _ => return invalid("unsupported HLAE EXR version or flags"),
    };
    let mut attributes = BTreeMap::new();
    loop {
        let name = read_name(&mut rest, max_name)?;
        if name.is_empty() {
            break;
        }
        let kind = read_name(&mut rest, max_name)?;
        if kind.is_empty() {
            return invalid("HLAE EXR attribute has no type");
        }
        let Some((size, data)) = rest.split_first_chunk::<4>() else {
            return invalid("HLAE EXR header is truncated");
        };
        let Some((value, tail)) = data.split_at_checked(u32::from_le_bytes(*size) as usize) else {
            return invalid("HLAE EXR attribute extends beyond the bounded header");
        };
        if attributes.insert(name, (kind, value)).is_some() {
            return invalid("duplicate HLAE EXR attribute");
        }
        rest = tail;
    }
    let required = |name: &str, kind: &str, size: usize| {
        attributes
            .get(name.as_bytes())
            .and_then(|&(actual, value)| {
                (actual == kind.as_bytes() && value.len() == size).then_some(value)
            })
            .ok_or_else(|| {
                HlaeCaptureArtifactError::Invalid(format!("missing or invalid HLAE EXR {name}"))
            })
    };
    let window = required("dataWindow", "box2i", 16)?;
    let [min_x, min_y, max_x, max_y] =
        std::array::from_fn(|i| i32::from_le_bytes(window[i * 4..][..4].try_into().unwrap()));
    let extent = |min: i32, max: i32, axis: &str| {
        u32::try_from(i64::from(max) - i64::from(min) + 1).map_err(|_| {
            HlaeCaptureArtifactError::Invalid(format!("HLAE EXR dataWindow {axis} is invalid"))
        })
    };
    if extent(min_x, max_x, "width")? != width || extent(min_y, max_y, "height")? != height {
        return invalid("HLAE EXR dataWindow disagrees with the capture dimensions");
    }
    if required("displayWindow", "box2i", 16)? != window
        || min_x <= -(i32::MAX / 2)
        || min_y <= -(i32::MAX / 2)
        || max_x >= i32::MAX / 2
        || max_y >= i32::MAX / 2
    {
        return invalid("HLAE EXR capture windows are invalid");
    }
    required("pixelAspectRatio", "float", 4)?;
    required("screenWindowCenter", "v2f", 8)?;
    required("screenWindowWidth", "float", 4)?;
    // "Z" followed by FLOAT, linearity and reserved bytes, 1x1 sampling
    // and the channel-list terminator.
    let channel = required("channels", "chlist", 19)?;
    if &channel[..2] != b"Z\0"
        || channel[2..6] != 2_i32.to_le_bytes()
        || channel[6] > 1
        || channel[7..10] != [0; 3]
        || channel[10..14] != 1_i32.to_le_bytes()
        || channel[14..18] != 1_i32.to_le_bytes()
        || channel[18] != 0
    {
        return invalid("HLAE EXR requires one full-resolution FLOAT Z channel");
    }
    let rows_per_block = match required("compression", "compression", 1)?[0] {
        0 => 1,
        3 => 16,
        _ => return invalid("unsupported HLAE EXR compression"),
    };
    let decreasing_y = match required("lineOrder", "lineOrder", 1)?[0] {
        0 => false,
        1 => true,
        _ => return invalid("invalid HLAE EXR scan line order"),
    };
    Ok(DepthLayout {
        header_bytes: bytes.len() - rest.len(),
        rows_per_block,
        decreasing_y,
        min_y,
    })
}

fn read_name<'a>(bytes: &mut &'a [u8], limit: usize) -> Result<&'a [u8], HlaeCaptureArtifactError> {
    let Some(end) = bytes.iter().position(|&b| b == 0) else {
        return invalid("HLAE EXR header is truncated");
    };
    if end > limit {
        return invalid("HLAE EXR attribute name or type is too long");
    }
    let (name, tail) = bytes.split_at(end);
    *bytes = &tail[1..];
    Ok(name)
}
