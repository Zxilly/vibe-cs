//! meshoptimizer vertex and triangle-index streams, as stored in the `MVTX` and
//! `MIDX` blocks of compiled Source 2 models.
//!
//! Decoding is delegated to `meshoptimizer-rs` (MIT), a pure-Rust port built
//! without its default `simd` feature, which removes its only `unsafe` code.
//! This module adds what that crate leaves to its caller: only codec versions 0
//! and 1, which CS2 ships, are accepted, and the decoded size is bounded before
//! anything is allocated. A buffer whose metadata says it is not compressed is
//! already raw and must not be passed here.
//!
//! The upstream test vectors below are covered by
//! ../licenses/meshoptimizer-MIT.txt.
#[cfg(test)]
mod tests;

use meshoptimizer_rs::{Workspace, codec};

use crate::{Result, SourceAssetError};

// The first byte of a stream: its kind and, in the low half, its version.
// Older models keep version 0.
const VERTEX_HEADERS: [u8; 2] = [0xa0, 0xa1];
const INDEX_HEADERS: [u8; 2] = [0xe0, 0xe1];

// Zero-filled vertex planes expand far beyond their encoded length, so the
// stream size alone does not bound the output. The largest buffer in the
// de_mirage map models is under 2 MiB.
const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;

fn invalid(message: String) -> SourceAssetError {
    SourceAssetError::InvalidResource { offset: 0, message }
}

fn admit(encoded: &[u8], headers: [u8; 2], count: usize, size: usize) -> Result<()> {
    if !encoded.first().is_some_and(|first| headers.contains(first)) {
        return Err(invalid(format!(
            "not a version 0 or 1 meshopt stream of the expected kind (first byte {:02x?})",
            encoded.first()
        )));
    }
    let bytes = count.saturating_mul(size);
    if bytes > MAX_DECODED_BYTES {
        return Err(SourceAssetError::LimitExceeded {
            kind: "decoded mesh buffer",
            actual: bytes as u64,
            limit: MAX_DECODED_BYTES as u64,
        });
    }
    Ok(())
}

fn corrupt(error: meshoptimizer_rs::Error) -> SourceAssetError {
    invalid(format!("invalid meshopt stream: {error}"))
}

/// Decodes `vertex_count` records of `vertex_size` bytes each. The size must be
/// a multiple of 4 no larger than 256. The result is
/// `vertex_count * vertex_size` bytes in the buffer's own input layout.
pub(crate) fn decode_meshopt_vertex_buffer(
    encoded: &[u8],
    vertex_count: usize,
    vertex_size: usize,
) -> Result<Vec<u8>> {
    admit(encoded, VERTEX_HEADERS, vertex_count, vertex_size)?;
    codec::decode_vertex_buffer(
        vertex_count,
        vertex_size,
        encoded,
        &mut Workspace::default(),
    )
    .map_err(corrupt)
}

/// Decodes a triangle list of `index_count` little-endian indices that are
/// `index_size` (2 or 4) bytes wide. Index values are not range checked: the
/// caller compares them with its vertex count.
pub(crate) fn decode_meshopt_index_buffer(
    encoded: &[u8],
    index_count: usize,
    index_size: usize,
) -> Result<Vec<u8>> {
    admit(encoded, INDEX_HEADERS, index_count, index_size)?;
    codec::decode_index_buffer(index_count, index_size, encoded, &mut Workspace::default())
        .map_err(corrupt)
}
