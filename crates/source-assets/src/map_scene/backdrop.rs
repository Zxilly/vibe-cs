//! Sky cubes, and the 2D sky: one of them drawn behind everything. The cubes
//! are shared with the cubemap fog, which usually colours itself from the 2D
//! sky's texture.
use serde::{Deserialize, Serialize};

use super::{
    encode::Writer,
    format::{invalid, view},
    texture::Encoding,
};
use crate::Result;

/// Larger sky faces are never shipped.
pub(crate) const MAX_CUBE_EDGE: u32 = 512;
/// Environment maps are shipped at most this large: water reflects them
/// through its waves.
pub(crate) const MAX_CAPTURE_EDGE: u32 = 128;

/// A cube of unsigned BC6H levels, or of BC1 ones in sRGB.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Cube {
    pub(super) encoding: Encoding,
    /// Face edge of the texture's largest level, which may not be shipped.
    pub(super) source_size: u32,
    /// Face edge of the first level.
    pub(super) size: u32,
    /// Level `i` has the edge `size >> i` and holds +X -X +Y -Y +Z -Z.
    pub(super) mips: Vec<Level>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Level {
    pub(super) offset: usize,
    pub(super) length: usize,
}

/// The 2D sky: a cube behind everything.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Backdrop {
    /// Index into the manifest's cubes.
    pub(super) cube: usize,
    /// Linear multiplier.
    pub(super) intensity: [f32; 3],
    /// Degrees about the vertical axis.
    pub(super) yaw: f32,
}

/// A sky cube, its blocks as stored.
#[derive(Debug, PartialEq)]
pub(crate) struct SceneCube {
    /// The texture's name: a cube that two parts name is stored once.
    pub(crate) name: String,
    /// [`Encoding::Bc6h`] or [`Encoding::Bc1`].
    pub(crate) encoding: Encoding,
    pub(crate) source_size: u32,
    /// Face edge of the first level.
    pub(crate) size: u32,
    /// Largest first; each holds six faces, +X -X +Y -Y +Z -Z.
    pub(crate) levels: Vec<Vec<u8>>,
}

/// The 2D sky.
#[derive(Debug, PartialEq)]
pub(crate) struct SceneBackdrop {
    pub(crate) cube: SceneCube,
    pub(crate) intensity: [f32; 3],
    pub(crate) yaw: f32,
}

impl Writer {
    /// The index of `cube`, which is stored unless a cube of its name is.
    pub(super) fn cube(&mut self, cube: SceneCube) -> Result<usize> {
        if let Some(&index) = self.cube_indices.get(&cube.name) {
            return Ok(index);
        }
        let mips = cube
            .levels
            .into_iter()
            .map(|level| {
                let length = level.len();
                self.stats.texture_bytes += length;
                Ok(Level {
                    offset: self.view(level)?,
                    length,
                })
            })
            .collect::<Result<_>>()?;
        let index = self.manifest.cubes.len();
        self.manifest.cubes.push(Cube {
            encoding: cube.encoding,
            source_size: cube.source_size,
            size: cube.size,
            mips,
        });
        self.cube_indices.insert(cube.name, index);
        Ok(index)
    }

    pub(super) fn backdrop(&mut self, backdrop: SceneBackdrop) -> Result<()> {
        let cube = self.cube(backdrop.cube)?;
        self.manifest.backdrop = Some(Backdrop {
            cube,
            intensity: backdrop.intensity,
            yaw: backdrop.yaw,
        });
        Ok(())
    }
}

pub(super) fn check_cubes(cubes: &[Cube], binary: &[u8]) -> Result<()> {
    for cube in cubes {
        if !matches!(cube.encoding, Encoding::Bc6h | Encoding::Bc1)
            || !(1..=MAX_CUBE_EDGE).contains(&cube.size)
            || cube.source_size < cube.size
            || cube.mips.is_empty()
        {
            return Err(invalid("sky cube"));
        }
        for (level, mip) in (0_u32..).zip(&cube.mips) {
            let edge = cube.size.checked_shr(level).unwrap_or(0);
            let length = cube
                .encoding
                .level_bytes(edge, edge)
                .and_then(|face| face.checked_mul(6));
            if edge == 0 || length != Some(mip.length) {
                return Err(invalid("sky cube level"));
            }
            view(binary, mip.offset, mip.length)?;
        }
    }
    Ok(())
}

pub(super) fn check(backdrop: &Backdrop, cubes: &[Cube]) -> Result<()> {
    if backdrop.cube >= cubes.len() {
        return Err(invalid("backdrop cube"));
    }
    Ok(())
}
