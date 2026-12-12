use serde::{Deserialize, Serialize};

/// A world-space grid of irradiance and direct-sun visibility for moving
/// actors. X varies fastest. Irradiance is (byte / 255)^2 * 4 and sun is linear.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ActorLighting<T> {
    pub(crate) origin: [f32; 3],
    pub(crate) step: f32,
    pub(crate) dimensions: [u32; 3],
    pub(crate) data: T,
}

pub(crate) const ACTOR_GRID_MAX_EDGE: u32 = 128;
pub(crate) const ACTOR_GRID_MAX_CELLS: u32 = 262_144;

/// Prefiltered HDR octahedral tiles. Each mip holds the same square tile grid,
/// with a one-eighth-tile seam gutter on all sides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalIbl<T> {
    pub(crate) slices: u16,
    pub(crate) mips: Vec<T>,
    pub(crate) probes: Vec<ReflectionProbe>,
}

pub(crate) const REFLECTION_EDGE: usize = 128;
pub(crate) const REFLECTION_MIPS: usize = 4;
pub(crate) const REFLECTION_MAX_SLICES: u16 = 256;
pub(crate) const REFLECTION_MAX_PROBES: usize = 1024;

pub(crate) fn reflection_columns(slices: u16) -> usize {
    (1..=16)
        .find(|edge| edge * edge >= usize::from(slices))
        .unwrap_or(16)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReflectionProbe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) normalization: Option<[f32; 4]>,
    pub(crate) slice: u16,
    pub(crate) origin: [f32; 3],
    pub(crate) rows: [[f32; 3]; 3],
    pub(crate) mins: [f32; 3],
    pub(crate) maxs: [f32; 3],
    pub(crate) projection_mins: [f32; 3],
    pub(crate) projection_maxs: [f32; 3],
    pub(crate) edge_fade: [f32; 3],
    pub(crate) priority: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Atmosphere {
    pub(crate) gradient: Option<FogLayer>,
    pub(crate) cubemap: Option<FogLayer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FogLayer {
    pub(crate) enabled: bool,
    pub(crate) start: f32,
    pub(crate) end: f32,
    pub(crate) max_opacity: f32,
    pub(crate) color: [f32; 3],
    pub(crate) height: Option<[f32; 3]>,
    pub(crate) exponent: f32,
    pub(crate) lod: f32,
}

/// The baked lighting of a map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lighting<T, LutData> {
    /// Source space, unit length, toward the sun.
    pub(crate) sun_direction: [f32; 3],
    /// Linear with the brightness applied; zero is no sun.
    pub(crate) sun_color: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sun_shadow: Option<SunShadow>,
    pub(crate) tonemap: Tonemap,
    pub(crate) exposure: Exposure,
    pub(crate) bloom: Option<Bloom>,
    pub(crate) color_correction: Option<ColorCorrection<LutData>>,
    /// Every enabled `post_processing_volume`, master included.
    pub(crate) post_volumes: Vec<super::super::NativePostVolume>,
    pub(crate) local_ibl: Option<LocalIbl<LutData>>,
    pub(crate) fog: Atmosphere,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) wet_weather: Option<crate::material::WetWeather>,
    /// Absent when every lit batch carries its light per vertex.
    pub(crate) lightmap: Option<Lightmap<T>>,
}

/// What stands in for a map without lighting data: no sun, a nearly linear
/// curve and no lightmap.
impl<T, LutData> Default for Lighting<T, LutData> {
    fn default() -> Self {
        Self {
            sun_direction: [0.0, 0.0, 1.0],
            sun_color: [0.0; 3],
            sun_shadow: None,
            tonemap: Tonemap::linear(1.0),
            exposure: Exposure::default(),
            bloom: None,
            color_correction: None,
            post_volumes: Vec::new(),
            local_ibl: None,
            fog: Atmosphere::default(),
            wet_weather: None,
            lightmap: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SunShadow {
    pub(crate) cast_shadows: bool,
    pub(crate) angular_diameter: f32,
    pub(crate) min_roughness: f32,
}

/// Master post volume's adaptation limits and VPOST bias scale.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Exposure {
    pub(crate) enabled: bool,
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) speed_up: f32,
    pub(crate) speed_down: f32,
    pub(crate) bias_scale: f32,
    /// Linear factor on an enabled volume's exposure, fixed or adapted, from
    /// the volume's base-two exposure compensation.
    pub(crate) compensation: f32,
    pub(crate) metering: Option<ExposureMetering>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExposureMetering {
    pub(crate) min_shadow_lum: f32,
    pub(crate) max_shadow_lum: f32,
    pub(crate) min_highlight_lum: f32,
    pub(crate) max_highlight_lum: f32,
    pub(crate) exposure_bias_shadows: f32,
    pub(crate) exposure_bias_highlights: f32,
}

impl ExposureMetering {
    pub(crate) fn valid(self) -> bool {
        (0.0..=self.max_shadow_lum).contains(&self.min_shadow_lum)
            && (0.0..=self.max_highlight_lum).contains(&self.min_highlight_lum)
            && [
                self.max_shadow_lum,
                self.max_highlight_lum,
                self.exposure_bias_shadows,
                self.exposure_bias_highlights,
            ]
            .into_iter()
            .all(f32::is_finite)
    }
}

impl Default for Exposure {
    fn default() -> Self {
        Self {
            enabled: false,
            min: 1.0,
            max: 1.0,
            speed_up: 1.0,
            speed_down: 2.0,
            bias_scale: 1.0,
            compensation: 1.0,
            metering: None,
        }
    }
}

impl Exposure {
    /// The exposure without metering: the lower bound, moved by the
    /// compensation that VRF applies to every enabled volume, locked or not.
    pub(crate) fn fixed(self) -> f32 {
        if self.enabled {
            self.min * self.compensation
        } else {
            self.min
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tonemap {
    /// Exposure and the fixed factor of the curve together.
    pub(crate) scale: f32,
    pub(crate) shoulder: f32,
    pub(crate) linear_strength: f32,
    pub(crate) linear_angle: f32,
    pub(crate) toe_strength: f32,
    pub(crate) toe_num: f32,
    pub(crate) toe_den: f32,
    /// Linear white point.
    pub(crate) white: f32,
}

/// A tightly packed RGBA8888 3D LUT. X (red) varies fastest, then Y (green) and Z (blue).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ColorCorrection<T> {
    pub(crate) size: usize,
    pub(crate) data: T,
}

pub(crate) fn lut_bytes(size: usize) -> Option<usize> {
    size.checked_pow(3)?.checked_mul(4)
}

/// The master VPOST's CS2 scene bloom; the five contributions run from fine to coarse.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bloom {
    pub(crate) add_strength: f32,
    pub(crate) screen_strength: f32,
    pub(crate) blur_strength: f32,
    pub(crate) threshold: f32,
    pub(crate) threshold_width: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skybox_strength: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) start_value: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) blend_mode: Option<u8>,
    pub(crate) weights: [f32; 5],
    pub(crate) tints: [[f32; 3]; 5],
}

impl Bloom {
    pub(crate) fn valid(&self) -> bool {
        self.blend_mode.is_none_or(|mode| mode <= 2)
            && [
                self.add_strength,
                self.screen_strength,
                self.blur_strength,
                self.threshold,
                self.threshold_width,
            ]
            .iter()
            .chain(&self.skybox_strength)
            .chain(&self.start_value)
            .chain(&self.weights)
            .chain(self.tints.iter().flatten())
            .all(|v| v.is_finite())
    }
}

impl Tonemap {
    /// The factor the game applies to the exposed scene before the curve.
    pub(crate) const PRE_SCALE: f32 = 2.8;

    /// The nearly straight curve used where no post processing gives one.
    pub(crate) fn linear(exposure: f32) -> Self {
        Self {
            scale: Self::PRE_SCALE * exposure,
            shoulder: 0.0,
            linear_strength: 0.001,
            linear_angle: 0.001,
            toe_strength: 1.0,
            toe_num: 1.0,
            toe_den: 1.0,
            white: 1.5_f32.exp2(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lightmap<T> {
    /// BC6H, one level.
    pub(crate) irradiance: T,
    /// BC1 in linear space. RG encode tangent XY, B the isotropic fraction.
    pub(crate) directional: Option<T>,
    /// BC4 or BC7, one level; one in a channel means shadowed.
    pub(crate) shadow: T,
    /// Picks the sun's channel of `shadow`.
    pub(crate) shadow_mask: [f32; 4],
    /// `atlas uv = stored lightmap uv * uv_scale`.
    pub(crate) uv_scale: [f32; 2],
}
