//! Block-compressed 3D probe atlases and direct-mapped decoded block cache.
use crate::{Result, VtexBlockFormat, read_vtex_volume};

use super::super::{
    AssetSource,
    lighting::{compiled, unusable},
};

/// Decoded blocks kept of each probe atlas kind, as a power of two.
const CACHE_BITS: u32 = 15;

/// A volume texture of 4x4 blocks, slice after slice.
#[derive(Debug)]
pub(super) struct Atlas {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) depth: usize,
    pub(super) blocks: Vec<u8>,
}

impl Atlas {
    pub(super) fn read(
        source: &mut impl AssetSource,
        name: &str,
        format: VtexBlockFormat,
        max_bytes: usize,
    ) -> Result<Self> {
        let volume = read_vtex_volume(&compiled(source, name)?, max_bytes)?;
        if volume.format != format {
            return Err(unusable(format!("{name} is not {format:?}")));
        }
        Ok(Self {
            width: volume.width as usize,
            height: volume.height as usize,
            depth: volume.depth as usize,
            blocks: volume.data,
        })
    }

    /// The block holding a texel, and the texel's place in it.
    pub(super) fn address(&self, [x, y, z]: [usize; 3]) -> (usize, usize) {
        let wide = self.width.div_ceil(4);
        let block = (z * self.height.div_ceil(4) + y / 4) * wide + x / 4;
        (block, (y % 4) * 4 + x % 4)
    }

    pub(super) fn block(&self, index: usize) -> &[u8; 16] {
        self.blocks[index * 16..]
            .first_chunk()
            .expect("a volume holds all the blocks of its size")
    }
}

/// Recently decoded blocks: neighbouring vertices sample the same ones, and a
/// whole atlas of floats can exceed a gigabyte.
#[derive(Debug)]
pub(super) struct Cache<T> {
    slots: Vec<Option<(u64, [T; 16])>>,
}

impl<T: Copy> Cache<T> {
    pub(super) fn new() -> Self {
        Self {
            slots: vec![None; 1 << CACHE_BITS],
        }
    }

    pub(super) fn texel(
        &mut self,
        atlas: usize,
        (block, texel): (usize, usize),
        decode: impl FnOnce() -> [T; 16],
    ) -> T {
        let key = (atlas as u64) << 40 | block as u64;
        #[allow(clippy::cast_possible_truncation, reason = "the top bits of the hash")]
        let slot = &mut self.slots
            [(key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - CACHE_BITS)) as usize];
        match slot {
            Some((held, texels)) if *held == key => texels[texel],
            _ => slot.insert((key, decode())).1[texel],
        }
    }
}
