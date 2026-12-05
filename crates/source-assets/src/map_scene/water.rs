//! Water surfaces, whose colour comes from their waves and depth rather than a
//! base texture. `T` stands for a texture, as in [`blend`](super::blend).
use serde::{Deserialize, Serialize};

use super::{backdrop::Cube, format::invalid, material::Material, texture::Slot};
use crate::SourceAssetError;

/// A water surface. Its colour comes from these, not from a base texture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Water<T> {
    /// Normal and height of the waves, linear.
    pub(crate) waves: T,
    /// Floating debris, with its height in alpha.
    pub(crate) debris: Option<T>,
    /// The environment map it reflects, where its reflection type takes one
    /// and one covers it.
    pub(crate) capture: Option<Capture>,
    #[serde(flatten)]
    pub(crate) params: WaterParams,
}

/// An environment map a water surface reflects: one cube of the world's
/// `env_cubemap` array and the box its reflections are corrected against.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Capture {
    /// Index into the scene's cubes, which the map's captures lead.
    pub(crate) cube: usize,
    /// The volume's placement: its origin, and world to volume rotation, one
    /// axis a row.
    pub(crate) origin: [f32; 3],
    pub(crate) rotation: [[f32; 3]; 3],
    /// The volume's box, which reflections are parallax corrected against.
    pub(crate) mins: [f32; 3],
    pub(crate) maxs: [f32; 3],
    /// Luminance of the capture along a world direction `n`, as
    /// `dot((n, 1), normalization)`; zero leaves the reflection as it is.
    pub(crate) normalization: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaterParams {
    /// Median measured depth, in Source units.
    pub(crate) depth: f32,
    /// In hundreds of units.
    pub(crate) max_depth: f32,
    /// Linear.
    pub(crate) fog_color: [f32; 3],
    pub(crate) fog_strength: f32,
    /// As stored.
    pub(crate) decay_color: [f32; 3],
    pub(crate) decay_strength: f32,
    pub(crate) fog_shadow_strength: f32,
    pub(crate) darkening: f32,
    pub(crate) wave_scale: [f32; 2],
    pub(crate) direction: f32,
    pub(crate) speed: f32,
    /// 1 to 4 wave octaves.
    pub(crate) iterations: u8,
    pub(crate) frequency_weights: [f32; 3],
    pub(crate) phase_offset: f32,
    pub(crate) sharpness: f32,
    pub(crate) normal_strength: f32,
    pub(crate) roughness: [f32; 2],
    pub(crate) debris_range: [f32; 2],
    pub(crate) debris_scale: f32,
    pub(crate) debris_sharpness: f32,
    pub(crate) debris_reflectance: f32,
    /// Linear.
    pub(crate) debris_tint: [f32; 3],
    pub(crate) reflectance: f32,
    pub(crate) fresnel_exponent: f32,
    pub(crate) specular_power: f32,
    /// How far the glint's normal is pushed past the wave normal, more with
    /// distance.
    pub(crate) specular_normal_multiple: f32,
    /// The glint's factor past `1 - threshold` is boosted by `strength`, so
    /// its core blooms.
    pub(crate) bloom_boost_strength: f32,
    pub(crate) bloom_boost_threshold: f32,
    /// `F_REFLECTION_TYPE`: 0 reflects `simple_sky_reflection`; 1 the
    /// environment map, and 2 screen space reflections over it.
    pub(crate) reflection_type: u8,
    /// Linear.
    pub(crate) simple_sky_reflection: [f32; 3],
    pub(crate) environment_brightness: f32,
    /// The environment map is read at the roughness `1 - glossiness`, blurred
    /// further with distance by `reflection_distance`.
    pub(crate) glossiness: f32,
    pub(crate) reflection_distance: f32,
}

impl<T> Water<T> {
    pub(crate) fn try_map<'a, U, E>(
        &'a self,
        mut f: impl FnMut(&'a T, Slot) -> Result<U, E>,
    ) -> Result<Water<U>, E> {
        Ok(Water {
            waves: f(&self.waves, Slot::Colour)?,
            debris: self
                .debris
                .as_ref()
                .map(|debris| f(debris, Slot::Colour))
                .transpose()?,
            capture: self.capture,
            params: self.params,
        })
    }
}

/// Water draws one to four wave octaves, and on no blend.
pub(super) fn check(material: &Material, water: &Water<usize>) -> Result<(), SourceAssetError> {
    let params = &water.params;
    if !(1..=4).contains(&params.iterations)
        || material.blend.is_some()
        || params.reflection_type > 2
        || (params.reflection_type == 0 && water.capture.is_some())
    {
        return Err(invalid("water"));
    }
    Ok(())
}

/// A capture names a cube, and an unrotated box that has volume.
pub(super) fn check_captures(
    materials: &[Material],
    cubes: &[Cube],
) -> Result<(), SourceAssetError> {
    for capture in materials
        .iter()
        .filter_map(|material| material.water.as_ref()?.capture.as_ref())
    {
        let numbers = capture
            .origin
            .iter()
            .chain(capture.rotation.as_flattened())
            .chain(&capture.mins)
            .chain(&capture.maxs)
            .chain(&capture.normalization);
        if capture.cube >= cubes.len()
            || numbers.into_iter().any(|value| !value.is_finite())
            || (0..3).any(|axis| capture.mins[axis] >= capture.maxs[axis])
        {
            return Err(invalid("water capture"));
        }
    }
    Ok(())
}
