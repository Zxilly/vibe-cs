use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::scene_types::NativeBackdrop;
use crate::map_light_probes::NativeActorProbes;
// ── Lighting, IBL, post-processing, fog & sky types ─────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeLightmap {
    pub irradiance: usize,
    pub directional: Option<usize>,
    pub shadow: usize,
    pub shadow_mask: [f32; 4],
    pub uv_scale: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeTonemap {
    pub shoulder: f32,
    pub linear_strength: f32,
    pub linear_angle: f32,
    pub toe_strength: f32,
    pub toe_num: f32,
    pub toe_den: f32,
    pub scale: f32,
    pub white: f32,
    pub gain: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeSunShadow {
    pub cast_shadows: bool,
    pub angular_diameter: f32,
    pub min_roughness: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeExposureMetering {
    pub min_shadow_lum: f32,
    pub max_shadow_lum: f32,
    pub min_highlight_lum: f32,
    pub max_highlight_lum: f32,
    pub exposure_bias_shadows: f32,
    pub exposure_bias_highlights: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeExposure {
    pub enabled: bool,
    pub min: f32,
    pub max: f32,
    pub speed_up: f32,
    pub speed_down: f32,
    pub bias_scale: f32,
    pub compensation: f32,
    pub metering: Option<NativeExposureMetering>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeBloom {
    pub add_strength: f32,
    pub screen_strength: f32,
    pub blur_strength: f32,
    pub threshold: f32,
    pub threshold_width: f32,
    pub skybox_strength: Option<f32>,
    pub start_value: Option<f32>,
    pub blend_mode: Option<u8>,
    pub weights: [f32; 5],
    pub tints: [[f32; 3]; 5],
}

/// Tightly packed RGBA8888 3D color-grading LUT. X (red) varies fastest, then Y (green), then Z (blue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeColorLut {
    pub size: usize,
    #[serde(with = "crate::fast_serde::bytes")]
    pub data: Vec<u8>,
}

/// Source 2 split-sum GGX environment BRDF lookup table (`textures/dev/brdf_lut.vtex`),
/// `edge x edge` tightly packed `RG16F` (4 bytes per texel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeBrdfLut {
    pub edge: u32,
    #[serde(with = "crate::fast_serde::bytes")]
    pub data: Vec<u8>,
}

/// One mip level of the prefiltered HDR octahedral reflection probe atlas (`RGB9_E5`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeIblMip {
    pub width: u32,
    pub height: u32,
    pub tile_edge: u32,
    /// Little-endian packed `RGB9_E5` texels (`width * height * 4` bytes).
    #[serde(with = "crate::fast_serde::bytes")]
    pub data: Vec<u8>,
}

/// One oriented parallax-corrected local reflection probe box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeReflectionProbe {
    pub slice: u16,
    pub origin: [f32; 3],
    pub rows: [[f32; 3]; 3],
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub projection_mins: [f32; 3],
    pub projection_maxs: [f32; 3],
    pub edge_fade: [f32; 3],
    pub priority: i32,
    /// Band 0+1 diffuse cosine-lobe luminance SH normalization coefficients in Source space.
    pub normalization: Option<[f32; 4]>,
}

/// Spatial acceleration grid mapping 3D Source-space cells to sorted reflection probe indices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeIblLookupGrid {
    pub origin: [f32; 3],
    pub cell_size: f32,
    pub dimensions: [u32; 3],
    /// Per-cell `[offset, count]` into [`Self::probe_indices`], indexed as `x + dx * (y + dy * z)`.
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub cells: Vec<[u32; 2]>,
    /// Deduplicated flat list of indices into [`NativeLocalIbl::probes`].
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub probe_indices: Vec<u16>,
}

/// Complete local IBL reflection atlas, probe OBBs, spatial lookup grid, and environment BRDF LUT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeLocalIbl {
    pub slices: u16,
    pub columns: u32,
    pub tile_edge: u32,
    pub mips: Vec<NativeIblMip>,
    pub probes: Vec<NativeReflectionProbe>,
    pub lookup_grid: NativeIblLookupGrid,
    pub environment_brdf: Option<NativeBrdfLut>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeLocalLightKind {
    Barn,
    Omni,
    Rect,
    Spot,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeLocalLightShape {
    pub width: f32,
    pub height: f32,
    pub inverse_near: f32,
    pub shear: [f32; 2],
    pub soft_x: f32,
    pub soft_y: f32,
    pub skirt: f32,
    pub skirt_near: f32,
    pub roundness: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub angle_segment_half_length: f32,
}

/// Decoded RGBA8 projection cookie texture for a barn/rect local light.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeLightCookie {
    pub width: u32,
    pub height: u32,
    #[serde(with = "crate::fast_serde::bytes")]
    pub rgba8: Vec<u8>,
}

/// Stationary or dynamic Source 2 local light (`light_barn`, `light_omni2`, `light_rect`, `light_spot`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeLocalLight {
    pub kind: NativeLocalLightKind,
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub color: [f32; 3],
    pub lumens: Option<f32>,
    pub range: f32,
    pub falloff: [f32; 3],
    pub shape_size: NativeLocalLightShape,
    pub baked_shadow_index: Option<u8>,
    pub min_roughness: f32,
    pub distance_fade: Option<[f32; 2]>,
    pub priority: Option<i32>,
    /// Authored `castshadows == 1` (runtime dynamic shadow map); `2` is baked-only.
    #[serde(default)]
    pub dynamic_shadows: bool,
    /// Authored `shadowmapsize` texels (`None` for the shipped `-1` engine default).
    #[serde(default)]
    pub shadow_map_size: Option<u32>,
    pub render_diffuse: bool,
    pub render_specular: bool,
    /// Rows of the world-to-illumination-box clip transform, with translation in W.
    pub illumination: Option<[[f32; 4]; 3]>,
    pub cookie: Option<String>,
    pub cookie_texture: Option<NativeLightCookie>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeFogLayer {
    pub enabled: bool,
    pub start: f32,
    pub end: f32,
    pub max_opacity: f32,
    pub color: [f32; 3],
    pub height: Option<[f32; 3]>,
    pub exponent: f32,
    pub lod: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeAtmosphere {
    pub gradient: Option<NativeFogLayer>,
    pub cubemap: Option<NativeFogLayer>,
    pub fog_backdrop: Option<NativeBackdrop>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeWetWeather {
    pub coverage: f32,
    pub drying: f32,
    pub rain: f32,
    pub ripples: f32,
    pub direction: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeLighting {
    pub sun_direction: [f32; 3],
    pub sun_color: [f32; 3],
    pub sun_shadow: Option<NativeSunShadow>,
    pub sky_color: [f32; 3],
    pub ground_color: [f32; 3],
    pub exposure: f32,
    pub exposure_params: NativeExposure,
    pub tonemap: NativeTonemap,
    pub bloom: Option<NativeBloom>,
    pub color_correction: Option<NativeColorLut>,
    pub local_ibl: Option<NativeLocalIbl>,
    pub environment_brdf: Option<NativeBrdfLut>,
    pub baked_local_lights: Vec<NativeLocalLight>,
    pub fog: NativeAtmosphere,
    pub wet_weather: Option<NativeWetWeather>,
    pub lightmap: Option<NativeLightmap>,
    pub has_light_probes: bool,
    pub actor_probes: Option<Arc<NativeActorProbes>>,
    pub post_volumes: Vec<NativePostVolume>,
}

/// Screen-space VPOST effects of one `post_processing_volume`, all zero when absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NativePostEffects {
    /// Radial distance from the screen centre (`length(uv * 2 - 1)`) where darkening starts.
    pub vignette_start: f32,
    /// Radial distance where darkening reaches `vignette_strength`.
    pub vignette_end: f32,
    pub vignette_strength: f32,
    /// Unsharp-mask clarity strength from `m_bHasLocalContrastParams`.
    pub local_contrast: f32,
    pub grain_strength: f32,
    pub chromatic_aberration: f32,
    /// `1.0` where the volume's VPOST grades through its color correction LUT.
    pub color_correction_weight: f32,
}

impl NativePostEffects {
    fn lerp(self, other: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            vignette_start: mix(self.vignette_start, other.vignette_start),
            vignette_end: mix(self.vignette_end, other.vignette_end),
            vignette_strength: mix(self.vignette_strength, other.vignette_strength),
            local_contrast: mix(self.local_contrast, other.local_contrast),
            grain_strength: mix(self.grain_strength, other.grain_strength),
            chromatic_aberration: mix(self.chromatic_aberration, other.chromatic_aberration),
            color_correction_weight: mix(
                self.color_correction_weight,
                other.color_correction_weight,
            ),
        }
    }
}

/// One enabled `post_processing_volume`: the master applies everywhere, others
/// blend over it by camera position.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NativePostVolume {
    pub master: bool,
    pub priority: i32,
    /// World-space AABB `[mins, maxs]`; `None` covers the whole map.
    pub bounds: Option<[[f32; 3]; 2]>,
    /// Distance outside `bounds` over which the volume's weight falls to zero.
    pub fade_distance: f32,
    pub effects: NativePostEffects,
}

impl NativePostVolume {
    /// The volume's blend weight for a camera at `eye` (Source world units).
    #[must_use]
    pub fn weight(&self, eye: [f32; 3]) -> f32 {
        let Some([mins, maxs]) = self.bounds else {
            return 1.0;
        };
        let outside = (0..3)
            .map(|axis| {
                (mins[axis] - eye[axis])
                    .max(eye[axis] - maxs[axis])
                    .max(0.0)
            })
            .map(|d| d * d)
            .sum::<f32>()
            .sqrt();
        if outside <= 0.0 {
            1.0
        } else if self.fade_distance > 0.0 {
            (1.0 - outside / self.fade_distance).max(0.0)
        } else {
            0.0
        }
    }
}

/// Blends every non-master volume over the master by priority (lowest first),
/// each weighted by [`NativePostVolume::weight`] at `eye`.
#[must_use]
pub fn blend_post_volumes(volumes: &[NativePostVolume], eye: [f32; 3]) -> NativePostEffects {
    let mut blended = volumes
        .iter()
        .find(|volume| volume.master)
        .map(|volume| volume.effects)
        .unwrap_or_default();
    let mut local: Vec<_> = volumes.iter().filter(|volume| !volume.master).collect();
    local.sort_by_key(|volume| volume.priority);
    for volume in local {
        let weight = volume.weight(eye);
        if weight > 0.0 {
            blended = blended.lerp(volume.effects, weight);
        }
    }
    blended
}
