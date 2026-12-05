//! The 3D skybox: a small world drawn behind the map with a scaled camera, on
//! a grid of its own.
use serde::{Deserialize, Serialize};

use super::{
    encode::Writer,
    fog::{GradientFog, check_gradient},
    format::{Manifest, invalid},
    geometry::{Batch, PositionGrid, check_batch, check_grid, position_grid},
};
use crate::{MapRenderBatch, Result};

/// The 3D skybox: a small world drawn behind the map with a scaled camera.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Sky {
    /// Where the map places it, in map space.
    pub(super) reference: [f32; 3],
    pub(super) camera: SkyCamera,
    pub(super) sun_direction: [f32; 3],
    pub(super) sun_color: [f32; 3],
    /// The skybox's own gradient fog, else the map's; in map units. Its view
    /// takes the map's cubemap fog.
    pub(super) gradient: Option<GradientFog>,
    /// The grid of `batches`, in sky space.
    pub(super) position: PositionGrid,
    /// In draw order; never lit by the map's lightmap.
    pub(super) batches: Vec<Batch>,
}

/// `sky position = (camera position - reference) / scale + origin`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct SkyCamera {
    pub(crate) origin: [f32; 3],
    pub(crate) scale: f32,
}

/// The 3D skybox. Its batches name textures of the same
/// [`Textures`](super::texture::Textures) as the map's, and are lit per vertex
/// if at all.
#[derive(Debug)]
pub(crate) struct SceneSky {
    pub(crate) reference: [f32; 3],
    pub(crate) camera: SkyCamera,
    pub(crate) sun_direction: [f32; 3],
    pub(crate) sun_color: [f32; 3],
    pub(crate) gradient: Option<GradientFog>,
    /// In sky space, in draw order.
    pub(crate) batches: Vec<MapRenderBatch>,
}

impl Writer {
    pub(super) fn sky(&mut self, sky: SceneSky) -> Result<()> {
        let position = position_grid(&sky.batches);
        let (batches, error) = self.batches(sky.batches, position)?;
        self.stats.max_sky_position_error = error;
        self.manifest.sky = Some(Sky {
            reference: sky.reference,
            camera: sky.camera,
            sun_direction: sky.sun_direction,
            sun_color: sky.sun_color,
            gradient: sky.gradient,
            position,
            batches,
        });
        Ok(())
    }
}

/// The skybox's batches, on its own grid and never lightmapped.
pub(super) fn check(manifest: &Manifest, sky: &Sky, binary: &[u8]) -> Result<()> {
    if sky.camera.scale <= 0.0 {
        return Err(invalid("sky camera scale"));
    }
    if let Some(gradient) = &sky.gradient {
        check_gradient(gradient)?;
    }
    check_grid(sky.position)?;
    for batch in &sky.batches {
        check_batch(manifest, batch, binary, false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
