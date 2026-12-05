//! The fog of the map's view: a gradient fog of one colour, and a cubemap fog
//! coloured by a sky cube. Values are as authored, in map units; the 3D
//! skybox's view converts them into its own.
use serde::{Deserialize, Serialize};

use super::{
    backdrop::{Cube, SceneCube},
    encode::Writer,
    format::invalid,
};
use crate::Result;

/// An `env_gradient_fog`. Equal heights mean no height term.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GradientFog {
    pub(crate) start: f32,
    pub(crate) end: f32,
    pub(crate) exponent: f32,
    /// Where the height term is one, and where it is zero.
    pub(crate) height_start: f32,
    pub(crate) height_end: f32,
    pub(crate) height_exponent: f32,
    /// Linear, times the strength.
    pub(crate) color: [f32; 3],
    pub(crate) opacity: f32,
}

/// An `env_cubemap_fog`. Equal heights mean no height term.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CubemapFog {
    #[serde(flatten)]
    pub(super) shape: CubemapFogShape,
    /// Index into the manifest's cubes.
    pub(super) cube: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CubemapFogShape {
    pub(crate) start: f32,
    pub(crate) end: f32,
    pub(crate) exponent: f32,
    /// Where the height term is one, and where it is zero.
    pub(crate) height_start: f32,
    pub(crate) height_end: f32,
    pub(crate) height_exponent: f32,
    /// How much denser fog sharpens the cube, from its blurriest level.
    pub(crate) lod_bias: f32,
    pub(crate) opacity: f32,
    /// Linear multiplier of the cube.
    pub(crate) brightness: f32,
    /// Degrees about the vertical axis.
    pub(crate) yaw: f32,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Fog {
    pub(super) gradient: Option<GradientFog>,
    pub(super) cubemap: Option<CubemapFog>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SceneCubemapFog {
    pub(crate) shape: CubemapFogShape,
    pub(crate) cube: SceneCube,
}

/// The fog of the map's view.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct SceneFog {
    pub(crate) gradient: Option<GradientFog>,
    pub(crate) cubemap: Option<SceneCubemapFog>,
}

impl Writer {
    pub(super) fn fog(&mut self, fog: SceneFog) -> Result<()> {
        let cubemap = match fog.cubemap {
            Some(cubemap) => Some(CubemapFog {
                shape: cubemap.shape,
                cube: self.cube(cubemap.cube)?,
            }),
            None => None,
        };
        self.manifest.fog = Fog {
            gradient: fog.gradient,
            cubemap,
        };
        Ok(())
    }
}

pub(super) fn check_gradient(fog: &GradientFog) -> Result<()> {
    let numbers = [
        fog.start,
        fog.end,
        fog.exponent,
        fog.height_start,
        fog.height_end,
        fog.height_exponent,
        fog.opacity,
    ];
    if numbers
        .iter()
        .chain(&fog.color)
        .any(|value| !value.is_finite())
        || fog.start >= fog.end
        || fog.exponent < 0.0
        || fog.height_exponent < 0.0
        || fog.color.iter().any(|&value| value < 0.0)
        || !(0.0..=1.0).contains(&fog.opacity)
    {
        return Err(invalid("gradient fog"));
    }
    Ok(())
}

pub(super) fn check(fog: &Fog, cubes: &[Cube]) -> Result<()> {
    if let Some(gradient) = &fog.gradient {
        check_gradient(gradient)?;
    }
    if let Some(CubemapFog { shape, cube }) = &fog.cubemap {
        let numbers = [
            shape.start,
            shape.end,
            shape.exponent,
            shape.height_start,
            shape.height_end,
            shape.height_exponent,
            shape.lod_bias,
            shape.opacity,
            shape.brightness,
            shape.yaw,
        ];
        if numbers.iter().any(|value| !value.is_finite())
            || shape.start >= shape.end
            || shape.exponent < 0.0
            || shape.height_exponent < 0.0
            || shape.brightness < 0.0
            || !(0.0..=1.0).contains(&shape.opacity)
            || *cube >= cubes.len()
        {
            return Err(invalid("cubemap fog"));
        }
    }
    Ok(())
}
