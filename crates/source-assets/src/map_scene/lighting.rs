//! The lighting of a scene: the sun, the lights shaded at run time, the
//! lightmap and the light of each vertex, and the checks that each batch is lit as its material and the scene
//! call for. `T` stands for a texture: the pixels of a lightmap on the way in,
//! an index into the manifest's textures on the way out.
use serde::{Deserialize, Serialize};

use super::{
    encode::Writer,
    format::{Manifest, invalid},
    geometry::{Batch, Chunk},
    material::Material,
    texture::{Encoding, texture},
};
use crate::{BatchLight, MapRenderBatch, Result, VtexMip};

/// Most lights a scene draws.
pub(crate) const MAX_LIGHTS: usize = 256;

/// The baked lighting of a map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lighting<T> {
    /// Source space, unit length, toward the sun.
    pub(crate) sun_direction: [f32; 3],
    /// Linear with the brightness applied; zero is no sun.
    pub(crate) sun_color: [f32; 3],
    /// Absent when every lit batch carries its light per vertex.
    pub(crate) lightmap: Option<Lightmap<T>>,
    /// Shaded at run time on every lit batch of the map, not its 3D skybox.
    pub(crate) lights: Vec<Light>,
}

/// What stands in for a map without lighting data: no sun and no lightmap.
impl<T> Default for Lighting<T> {
    fn default() -> Self {
        Self {
            sun_direction: [0.0, 0.0, 1.0],
            sun_color: [0.0; 3],
            lightmap: None,
            lights: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lightmap<T> {
    /// BC6H, one level.
    pub(crate) irradiance: T,
    /// BC4, BC5 or BC7, one level: the baked shadows of up to four lights,
    /// channel by channel, one where shadowed. A BC4 holds the sun's alone,
    /// one block of zeros when it has none.
    pub(crate) shadow: T,
    /// The channel of `shadow` that holds the sun's shadows.
    pub(crate) sun_channel: Option<u8>,
    /// `atlas uv = stored lightmap uv * uv_scale`.
    pub(crate) uv_scale: [f32; 2],
}

/// A light that the game shades at run time, as `lighting_barn.slang` shades
/// it: a frustum and a box it lights inside of, faded toward their edges.
/// Source space. `p` stands for the point `(x, y, z, 1)` lit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Light {
    /// Rows of the clip transform: `clip[i] = dot(frustum[i], p)`. Lit where
    /// `clip / clip.w` is within `(-1, 1)` in x and y and `(0, 1)` in z.
    pub(crate) frustum: [[f32; 4]; 4],
    /// Rows into the light's box, lit where each `dot(bounds[i], p)` is
    /// within one; all zero when it has none.
    pub(crate) bounds: [[f32; 4]; 3],
    /// The corners of a box holding all it lights, for culling.
    pub(crate) reach: [[f32; 3]; 2],
    /// `w` zero: `xyz` is the unit direction toward the light, which does not
    /// fall off. Otherwise `xyz` is where it shines from, and it falls off as
    /// `w / max(distance², w)`.
    pub(crate) position: [f32; 4],
    /// Linear, with the brightness applied.
    pub(crate) color: [f32; 3],
    /// `smoothstep(0, 1, x + y * distance)`.
    pub(crate) distance_fade: [f32; 2],
    /// Fade rates over the frustum's depth from its near and far planes,
    /// `smoothstep(0, 1, z * x)` and `smoothstep(0, 1, (1 - z) * y)`; zero
    /// is no fade.
    pub(crate) skirt: [f32; 2],
    /// `saturate(x + y * dot(forward, toward the light))`, toward the nearest
    /// point of `±segment` around `position` when that is not zero.
    pub(crate) angle_fade: [f32; 2],
    /// Unit.
    pub(crate) forward: [f32; 3],
    pub(crate) segment: [f32; 3],
    /// The soft edge of the frustum: inner extents in x and y and the
    /// roundness, zero for a rectangle (`GetBarnLightSoftEdge`).
    pub(crate) edge: [f32; 3],
    /// The channel of the baked shadows that holds the light's; absent when it
    /// has none.
    pub(crate) channel: Option<u8>,
}

/// One level of a lightmap texture, its blocks as stored.
#[derive(Debug, PartialEq)]
pub(crate) struct LightmapImage {
    pub(crate) encoding: Encoding,
    pub(crate) level: VtexMip,
}

impl Writer {
    pub(super) fn lighting(&mut self, lighting: Lighting<LightmapImage>) -> Result<()> {
        let lightmap = lighting
            .lightmap
            .map(|lightmap| -> Result<_> {
                let mut level =
                    |image: LightmapImage| self.texture(image.encoding, vec![image.level]);
                Ok(Lightmap {
                    irradiance: level(lightmap.irradiance)?,
                    shadow: level(lightmap.shadow)?,
                    sun_channel: lightmap.sun_channel,
                    uv_scale: lightmap.uv_scale,
                })
            })
            .transpose()?;
        self.manifest.lighting = Lighting {
            sun_direction: lighting.sun_direction,
            sun_color: lighting.sun_color,
            lightmap,
            lights: lighting.lights,
        };
        Ok(())
    }

    /// The lightmap coordinates and probe light of a chunk. Light is never left
    /// out: every lit batch has its probe light, and a lightmapped one its
    /// lightmap coordinates as well.
    pub(super) fn light_views(
        &mut self,
        batch: &MapRenderBatch,
        chunk: &Chunk,
    ) -> Result<(Option<usize>, Option<usize>)> {
        let (coordinates, light) = match &batch.light {
            BatchLight::None => (None, None),
            BatchLight::Lightmap { coordinates, light } => (Some(coordinates), Some(light)),
            BatchLight::Vertex(light) | BatchLight::Stream(light) => (None, Some(light)),
        };
        let lightmap_uvs = coordinates
            .map(|coordinates| {
                self.view(chunk.vertices.iter().flat_map(|&vertex| {
                    let [u, v] = coordinates[vertex as usize].map(u16::to_le_bytes);
                    [u[0], u[1], v[0], v[1]]
                }))
            })
            .transpose()?;
        let light = light
            .map(|light| {
                self.view(
                    chunk
                        .vertices
                        .iter()
                        .flat_map(|&vertex| light[vertex as usize]),
                )
            })
            .transpose()?;
        Ok((lightmap_uvs, light))
    }
}

/// Whether the scene has a lightmap, whose two textures are of their kinds,
/// the sun's shadows in one of the shadow texture's channels, and whether its
/// lights are whole. A material can name a BC7 shadow texture as a colour, or a
/// BC4 or BC5 one as a mask; the renderer makes the lightmap's texture apart
/// from any material's, as it clamps where a material's repeats.
pub(super) fn check_lighting(manifest: &Manifest) -> Result<bool> {
    let lighting = &manifest.lighting;
    if lighting.lights.len() > MAX_LIGHTS || !lighting.lights.iter().all(whole_light) {
        return Err(invalid("light"));
    }
    let Some(lightmap) = &lighting.lightmap else {
        return Ok(false);
    };
    for (index, encodings) in [
        (lightmap.irradiance, &[Encoding::Bc6h][..]),
        (
            lightmap.shadow,
            &[Encoding::Bc4, Encoding::Bc5, Encoding::Bc7][..],
        ),
    ] {
        let texture = texture(&manifest.textures, index)?;
        if !encodings.contains(&texture.encoding) || texture.mips.len() != 1 {
            return Err(invalid("lightmap texture"));
        }
    }
    let channels = match texture(&manifest.textures, lightmap.shadow)?.encoding {
        Encoding::Bc4 => 1,
        Encoding::Bc5 => 2,
        _ => 4,
    };
    if lightmap
        .sun_channel
        .is_some_and(|channel| channel >= channels)
    {
        return Err(invalid("sun shadow channel"));
    }
    Ok(true)
}

/// Finite, with a channel of the four and light that is not negative. A
/// light's channel may lie past what a two-channel lightmap holds, which the
/// game reads as unshadowed there and fully shadowed in the fourth.
pub(crate) fn whole_light(light: &Light) -> bool {
    let finite = light
        .frustum
        .iter()
        .chain(&light.bounds)
        .chain([&light.position])
        .flatten()
        .chain(light.reach.iter().flatten())
        .chain(&light.color)
        .chain(&light.distance_fade)
        .chain(&light.skirt)
        .chain(&light.angle_fade)
        .chain(&light.forward)
        .chain(&light.segment)
        .chain(&light.edge)
        .all(|value| value.is_finite());
    finite
        && light.color.iter().all(|&value| value >= 0.0)
        && light.position[3] >= 0.0
        && light.channel.is_none_or(|channel| channel < 4)
}

/// A lit batch has probe light, and lightmap coordinates only when the scene
/// has a lightmap, or else perhaps shadows and, when its material is lit from
/// behind, the light off its back; an unlit one none of them.
pub(super) fn check_batch_light(
    batch: &Batch,
    material: &Material,
    lightmapped: bool,
) -> Result<()> {
    if batch.light.is_some() == material.unlit
        || (batch.lightmap_uvs.is_some() && (material.unlit || !lightmapped))
        || (batch.shadows.is_some() && (material.unlit || batch.lightmap_uvs.is_some()))
        || (batch.back_light.is_some()
            && (!material.lit_from_behind() || batch.lightmap_uvs.is_some()))
    {
        return Err(invalid("batch light"));
    }
    Ok(())
}
