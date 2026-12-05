//! What a scene says about shading beyond one base colour: blended layers,
//! water, atlas animation and baked lighting. Each type is written into the
//! manifest as it stands. `T` stands for a texture: what the encoder is given
//! (a source path, or the pixels of a lightmap) on the way in, an index into the
//! manifest's textures on the way out.
use serde::{Deserialize, Serialize};

use crate::{map_render::material::MapMaterialEffects, material::LayerOcclusion};

/// `[a, b, tx, c, d, ty]`: `u' = a*u + b*v + tx`, `v' = c*u + d*v + ty`, applied
/// to the raw coordinate set.
pub(crate) type Affine = [f32; 6];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TwoTexture<T> {
    pub(crate) texture: T,
    pub(crate) primary_uv: Affine,
    pub(crate) secondary_uv: Affine,
    pub(crate) offset_rate: Option<[f32; 2]>,
}
/// Three rows of four: `out.r = m0*r + m1*g + m2*b + m3`, and so on.
pub(crate) type ColorMatrix = [f32; 12];

/// Linear shading inputs, ordered with the authored blend. Normal RG is a
/// hemi-octahedral tangent normal; B is the roughness of the same sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SurfaceLayer<T> {
    pub(crate) normal_roughness: Option<T>,
    pub(crate) normal_uv: Affine,
    pub(crate) normal_uv_set: u8,
    pub(crate) occlusion: Option<T>,
    pub(crate) occlusion_channel: OcclusionChannel,
    pub(crate) occlusion_uv: Affine,
    pub(crate) occlusion_uv_set: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OcclusionChannel {
    R,
    B,
    A,
}

impl<T> SurfaceLayer<T> {
    pub(crate) fn coordinates(&self) -> impl Iterator<Item = (u8, Affine)> {
        self.normal_roughness
            .iter()
            .map(|_| (self.normal_uv_set, self.normal_uv))
            .chain(
                self.occlusion
                    .iter()
                    .map(|_| (self.occlusion_uv_set, self.occlusion_uv)),
            )
    }
}

/// What a texture of a blend or water material may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// BC1, BC3, BC7 or RGBA.
    Colour,
    /// Also a single channel, which some blend masks are.
    ColourOrMask,
}

/// A second (and third) layer over the material's own colour, which is layer 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Blend<T> {
    /// Layers weighted by their height maps and the vertex paint.
    Height {
        new_blending: bool,
        /// Linear; what vertex paint colour is mixed into.
        color_tint: [f32; 3],
        model_tint_amount: f32,
        /// One to three, layer 1 first.
        layers: Vec<HeightLayer<T>>,
        overlay: Option<ColorOverlay<T>>,
    },
    /// Two layers weighted by the vertex paint and a blend modulation mask.
    Mask {
        layer2: T,
        layer1_uv: Affine,
        layer2_uv: Affine,
        /// Linear.
        tint1: [f32; 3],
        tint2: [f32; 3],
        /// Absent when the paint alone is the weight.
        mask: Option<BlendMask<T>>,
    },
    /// A texture on the second coordinate set, multiplied or laid over.
    Decal { texture: T, multiply: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HeightLayer<T> {
    pub(crate) texture: T,
    pub(crate) height: T,
    #[serde(flatten)]
    pub(crate) params: LayerParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LayerParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) distance_softness: Option<f32>,
    /// 0 biplanar, 1 the first coordinate set, 2 the second.
    pub(crate) uv_set: u8,
    pub(crate) uv: Affine,
    /// Colour correction where the tint mask is zero; absent is none.
    pub(crate) correct: Option<ColorMatrix>,
    /// Correction and tint where the tint mask is one.
    pub(crate) tinted: ColorMatrix,
    /// Contrast and brightness of the height texture's tint mask.
    pub(crate) tint_mask: [f32; 2],
    pub(crate) model_tint: bool,
    pub(crate) vertex_color_mode: u8,
    pub(crate) height_scale: f32,
    pub(crate) height_zero: f32,
    pub(crate) softness: f32,
    pub(crate) mask_with_height: f32,
    pub(crate) underlying: f32,
    pub(crate) color_overlay: f32,
    pub(crate) color_replace: f32,
    pub(crate) facing: Option<Facing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) border_roughness: Option<crate::material::LayerBorder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) occlusion: Option<LayerOcclusion>,
}

/// Limits a layer to surfaces that face a direction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Facing {
    /// Source space.
    pub(crate) direction: [f32; 3],
    pub(crate) spread: f32,
    pub(crate) softness: f32,
}

/// One colour variation texture shared by the layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ColorOverlay<T> {
    pub(crate) texture: T,
    #[serde(flatten)]
    pub(crate) params: OverlayParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverlayParams {
    pub(crate) uv_set: u8,
    pub(crate) uv: Affine,
    pub(crate) layer_strength: [f32; 3],
    pub(crate) mask_strength: [f32; 3],
    pub(crate) darkness: f32,
    pub(crate) brightness: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BlendMask<T> {
    pub(crate) texture: T,
    #[serde(flatten)]
    pub(crate) params: MaskParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct MaskParams {
    pub(crate) channel: Channel,
    pub(crate) uv: Affine,
    pub(crate) softness: Softness,
    pub(crate) border: Option<Border>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Channel {
    R,
    G,
    A,
}

/// How wide the transition between the two layers is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "camelCase")]
pub(crate) enum Softness {
    Constant { value: f32 },
    MaskRed,
    PaintAlpha,
}

/// A tint along the transition, on layer 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Border {
    pub(crate) offset: f32,
    pub(crate) softness: f32,
    pub(crate) strength: f32,
    /// Linear.
    pub(crate) tint: [f32; 3],
}

impl<T> Blend<T> {
    /// The same blend with every texture replaced by what `f` makes of it.
    pub(crate) fn try_map<'a, U, E>(
        &'a self,
        mut f: impl FnMut(&'a T, Slot) -> Result<U, E>,
    ) -> Result<Blend<U>, E> {
        Ok(match self {
            Self::Height {
                new_blending,
                color_tint,
                model_tint_amount,
                layers,
                overlay,
            } => Blend::Height {
                new_blending: *new_blending,
                color_tint: *color_tint,
                model_tint_amount: *model_tint_amount,
                layers: layers
                    .iter()
                    .map(|layer| {
                        Ok(HeightLayer {
                            texture: f(&layer.texture, Slot::Colour)?,
                            height: f(&layer.height, Slot::Colour)?,
                            params: layer.params.clone(),
                        })
                    })
                    .collect::<Result<_, E>>()?,
                overlay: overlay
                    .as_ref()
                    .map(|overlay| {
                        Ok(ColorOverlay {
                            texture: f(&overlay.texture, Slot::Colour)?,
                            params: overlay.params,
                        })
                    })
                    .transpose()?,
            },
            Self::Mask {
                layer2,
                layer1_uv,
                layer2_uv,
                tint1,
                tint2,
                mask,
            } => Blend::Mask {
                layer2: f(layer2, Slot::Colour)?,
                layer1_uv: *layer1_uv,
                layer2_uv: *layer2_uv,
                tint1: *tint1,
                tint2: *tint2,
                mask: mask
                    .as_ref()
                    .map(|mask| {
                        Ok(BlendMask {
                            texture: f(&mask.texture, Slot::ColourOrMask)?,
                            params: mask.params,
                        })
                    })
                    .transpose()?,
            },
            Self::Decal { texture, multiply } => Blend::Decal {
                texture: f(texture, Slot::Colour)?,
                multiply: *multiply,
            },
        })
    }
}

/// A water surface. Its colour comes from these, not from a base texture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Water<T> {
    /// Normal and height of the waves, linear.
    pub(crate) waves: T,
    pub(crate) shader: crate::material::WaterShader<T>,
    /// Floating debris, with its height in alpha.
    pub(crate) debris: Option<T>,
    #[serde(flatten)]
    pub(crate) params: WaterParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaterParams {
    /// Median measured depth, in Source units.
    pub(crate) depth: f32,
    /// Authored offset used for view-dependent displacement and refraction.
    pub(crate) plane_offset: f32,
    /// Cubemap glossiness, independent of the painted wave roughness.
    pub(crate) glossiness: f32,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skybox_fade: Option<WaterSkyboxFade>,
}

/// The full-size water's transition into the 3D skybox copy, in Source XY.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct WaterSkyboxFade {
    pub(crate) min: [f32; 2],
    pub(crate) max: [f32; 2],
    pub(crate) range: f32,
}

impl<T> Water<T> {
    pub(crate) fn try_map<'a, U, E>(
        &'a self,
        mut f: impl FnMut(&'a T, Slot) -> Result<U, E>,
    ) -> Result<Water<U>, E> {
        Ok(Water {
            waves: f(&self.waves, Slot::Colour)?,
            shader: match &self.shader {
                crate::material::WaterShader::Fancy(params) => {
                    crate::material::WaterShader::Fancy(*params)
                }
                crate::material::WaterShader::Flow(flow) => {
                    crate::material::WaterShader::Flow(crate::material::FlowWater {
                        flow_map: f(&flow.flow_map, Slot::Colour)?,
                        noise_map: f(&flow.noise_map, Slot::Colour)?,
                        params: flow.params,
                    })
                }
            },
            debris: self
                .debris
                .as_ref()
                .map(|debris| f(debris, Slot::Colour))
                .transpose()?,
            params: self.params,
        })
    }
}

/// A sprite atlas stepped through in time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Animation {
    /// Columns and rows.
    pub(crate) grid: [u32; 2],
    pub(crate) frames: u32,
    pub(crate) frame_seconds: f32,
    pub(crate) offset_seconds: f32,
}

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

pub(crate) const REFLECTION_EDGE: usize = 64;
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MapMaterialResponse<T> {
    pub(crate) effects: MapMaterialEffects<T>,
    pub(crate) metalness: f32,
    pub(crate) reflectance: Option<f32>,
    pub(crate) metalness_texture: bool,
    pub(crate) glass: Option<Glass<T>>,
    pub(crate) parallax: Option<Parallax<T>>,
    pub(crate) detail: Vec<Detail<T>>,
    pub(crate) water_refraction_limit: Option<f32>,
}

/// CS2's complex detail uses a blend mask; environment detail is per layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Detail<T> {
    pub(crate) layer: u8,
    pub(crate) color: Option<T>,
    pub(crate) normal: Option<T>,
    pub(crate) mask: Option<T>,
    pub(crate) mode: DetailMode,
    pub(crate) uv: Affine,
    pub(crate) uv_set: u8,
    pub(crate) mask_uv_set: u8,
    pub(crate) strength: f32,
    pub(crate) blend_factor: f32,
    pub(crate) blend_to_full: f32,
    pub(crate) gamma22: bool,
    pub(crate) tint: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DetailMode {
    Mod2x,
    Overlay,
    Normal,
    OverlayNormal,
    Environment,
    Lightmapped,
}

impl<T> Detail<T> {
    pub(crate) fn textures(&self) -> impl Iterator<Item = (&T, Slot)> {
        self.color
            .iter()
            .chain(&self.normal)
            .map(|name| (name, Slot::Colour))
            .chain(self.mask.iter().map(|name| (name, Slot::ColourOrMask)))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Glass<T> {
    pub(crate) tint: Option<T>,
    pub(crate) opacity_range: [f32; 2],
    pub(crate) roughness: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Parallax<T> {
    pub(crate) mask: T,
    pub(crate) layers: [ParallaxLayer<T>; 2],
    pub(crate) emissive_fresnel: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ParallaxLayer<T> {
    pub(crate) color: T,
    pub(crate) offset: f32,
    pub(crate) refraction: f32,
    pub(crate) blur: [f32; 2],
    pub(crate) emissive: [f32; 3],
}

impl<T> MapMaterialResponse<T> {
    pub(crate) fn textures(&self) -> impl Iterator<Item = (&T, Slot)> {
        self.glass
            .iter()
            .filter_map(|glass| glass.tint.as_ref())
            .map(|tint| (tint, Slot::Colour))
            .chain(self.parallax.iter().flat_map(|parallax| {
                [
                    (&parallax.mask, Slot::ColourOrMask),
                    (&parallax.layers[0].color, Slot::Colour),
                    (&parallax.layers[1].color, Slot::Colour),
                ]
            }))
    }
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

    pub(crate) fn valid(self) -> bool {
        self.min > 0.0
            && self.max >= self.min
            && self.speed_up >= 0.0
            && self.speed_down >= 0.0
            && self.bias_scale > 0.0
            && self.compensation > 0.0
            && self.metering.is_none_or(ExposureMetering::valid)
            && [
                self.min,
                self.max,
                self.speed_up,
                self.speed_down,
                self.bias_scale,
                self.compensation,
            ]
            .into_iter()
            .all(f32::is_finite)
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
