use crate::{Kv3Value, Result, SourceAssetError};

use super::{
    FoliageNoise, FoliageParams, FoliageWind, SelfIllumParams, TransmissiveParams, surface,
};

pub(crate) fn srgb_to_linear(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn linear_to_srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// The `{ m_name, value }` lists of a material.
pub(crate) struct Params<'a>(pub(crate) &'a Kv3Value);

impl<'a> Params<'a> {
    pub(crate) fn self_illum(&self, shader: &str) -> Result<Option<SelfIllumParams<String>>> {
        // Any CS2 `csgo_*` world shader may enable `F_SELF_ILLUM` (e.g. `csgo_static_overlay`, `csgo_environment`).
        if !shader.starts_with("csgo_") || self.integer("m_intParams", "F_SELF_ILLUM")? != 1 {
            return Ok(None);
        }
        Ok(Some(SelfIllumParams {
            mask_texture: self.texture_path("g_tSelfIllumMask")?,
            tint: self.rgb("g_vSelfIllumTint", 1.0)?.map(srgb_to_linear),
            brightness: self.number("g_flSelfIllumBrightness", 0.0)?,
            scale: self.number("g_flSelfIllumScale", 1.0)?,
            albedo_factor: self.number("g_flSelfIllumAlbedoFactor", 1.0)?,
            scroll_speed: self.pair("g_vSelfIllumScrollSpeed", 0.0)?,
            use_secondary_uv: self.flag("g_bUseSecondaryUvForSelfIllum")?
                || (shader == "csgo_vertexlitgeneric" && self.flag("F_FORCE_UV2")?),
        }))
    }

    pub(crate) fn transmissive(&self, shader: &str) -> Result<Option<TransmissiveParams<String>>> {
        if !matches!(shader, "csgo_foliage" | "csgo_complex")
            || !self.flag("F_TRANSMISSIVE_BACKFACE_NDOTL")?
        {
            return Ok(None);
        }
        let use_albedo = self.flag("F_USE_ALBEDO_FOR_TRANSMISSIVE")?;
        let texture = self.texture_path("g_tTransmissiveColor")?;
        if !use_albedo && texture.is_none() {
            return Ok(None);
        }
        Ok(Some(TransmissiveParams {
            texture,
            use_albedo,
            disable_shadows: self.flag("F_DISABLE_TRANSMISSIVE_SHADOWS")?,
        }))
    }

    pub(crate) fn foliage(&self) -> Result<FoliageParams<String>> {
        let animation = self.integer("m_intParams", "F_VERTEX_ANIMATION")?;
        let wind = if self.flag("F_FOLIAGE_ANIMATION")? {
            // Deflection has a separate vertex layout from sway and noise.
            None
        } else {
            match animation {
                1 => Some(FoliageWind::Sway {
                    sway: self.foliage_motion("Sway")?,
                    flutter: self.foliage_motion("Flutter")?,
                }),
                2 => Some(FoliageWind::Noise {
                    layers: [self.foliage_noise(1)?, self.foliage_noise(2)?],
                    use_env_wind: self.flag("g_bUseEnvWind")?,
                }),
                _ => None,
            }
        };
        Ok(FoliageParams {
            surface: surface::foliage(self)?,
            noise_map: self.texture_path("g_tNoiseMap")?,
            wind,
        })
    }

    fn foliage_motion(&self, name: &str) -> Result<[f32; 4]> {
        Ok([
            self.number(&format!("g_fl{name}Amount"), 0.25)?,
            self.number(&format!("g_fl{name}Speed"), 1.0)?,
            self.number(&format!("g_fl{name}NoiseScale"), 1.0)?,
            self.number(&format!("g_fl{name}Falloff"), 1.0)?,
        ])
    }

    fn foliage_noise(&self, layer: u8) -> Result<FoliageNoise> {
        Ok(FoliageNoise {
            scale: self.rgb(&format!("g_vNoise{layer}Scale"), 0.0)?,
            speed: self.rgb(&format!("g_vNoise{layer}Speed"), 0.0)?,
            strength: self.number(&format!("g_flNoise{layer}Strength"), 0.0)?,
            falloff: self.number(&format!("g_flNoise{layer}MaskFalloff"), 1.0)?,
        })
    }

    pub(in crate::material) fn number(&self, name: &str, default: f32) -> Result<f32> {
        Ok(self.float(name)?.unwrap_or(default))
    }

    pub(in crate::material) fn rgb(&self, name: &str, default: f32) -> Result<[f32; 3]> {
        Ok(self
            .vector(name)?
            .map_or([default; 3], |[r, g, b, _]| [r, g, b]))
    }

    pub(in crate::material) fn texture_path(&self, name: &str) -> Result<Option<String>> {
        Ok(self.texture(name)?.map(|path| path.replace('\\', "/")))
    }

    pub(in crate::material) fn find(
        &self,
        list: &str,
        name: &str,
        value: &str,
    ) -> Result<Option<&'a Kv3Value>> {
        let Some(items) = self.0.get(list) else {
            return Ok(None);
        };
        for item in items.array()? {
            if item.field("m_name")?.string()? == name {
                return item.field(value).map(Some);
            }
        }
        Ok(None)
    }

    /// Zero when absent, which is the default of every switch read here.
    pub(in crate::material) fn integer(&self, list: &str, name: &str) -> Result<i64> {
        match self.find(list, name, "m_nValue")? {
            None => Ok(0),
            Some(Kv3Value::Bool(value)) => Ok(i64::from(*value)),
            Some(value) => value.integer(),
        }
    }

    /// For integers whose default is not zero.
    pub(in crate::material) fn integer_or(&self, name: &str, default: i64) -> Result<i64> {
        match self.find("m_intParams", name, "m_nValue")? {
            None => Ok(default),
            Some(_) => self.integer("m_intParams", name),
        }
    }

    pub(in crate::material) fn flag(&self, name: &str) -> Result<bool> {
        Ok(self.integer("m_intParams", name)? != 0)
    }

    pub(in crate::material) fn attribute(&self, name: &str) -> Result<bool> {
        Ok(self.integer("m_intAttributes", name)? != 0)
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "shader parameters are stored at single precision"
    )]
    pub(in crate::material) fn float(&self, name: &str) -> Result<Option<f32>> {
        let Some(value) = self.find("m_floatParams", name, "m_flValue")? else {
            return Ok(None);
        };
        finite(name, [value.float()? as f32]).map(|[value]| Some(value))
    }

    /// The first two components of a vector.
    pub(in crate::material) fn pair(&self, name: &str, default: f32) -> Result<[f32; 2]> {
        Ok(self
            .vector(name)?
            .map_or([default; 2], |value| [value[0], value[1]]))
    }

    pub(in crate::material) fn vector(&self, name: &str) -> Result<Option<[f32; 4]>> {
        let Some(value) = self.find("m_vectorParams", name, "m_value")? else {
            return Ok(None);
        };
        finite(name, value.vector::<4>()?).map(Some)
    }

    pub(in crate::material) fn texture(&self, name: &str) -> Result<Option<&'a str>> {
        let Some(value) = self.find("m_textureParams", name, "m_pValue")? else {
            return Ok(None);
        };
        Ok(Some(value.string()?).filter(|path| !path.is_empty()))
    }
}

fn finite<const N: usize>(name: &str, values: [f32; N]) -> Result<[f32; N]> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(values)
    } else {
        Err(SourceAssetError::InvalidKv3(format!(
            "material parameter {name} is not finite"
        )))
    }
}
