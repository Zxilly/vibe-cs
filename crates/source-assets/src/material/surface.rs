//! CS2 material input layouts from Source 2 Viewer v21.1, Renderer/Shaders/csgo
//! and its shared height-layer, two-way blend and generic material functions (MIT).
use super::{
    Params,
    blend::{Pivot, compose, environment_transform, named_transform},
};
use crate::{
    Result,
    map_scene::{Affine, Blend, OcclusionChannel, SurfaceLayer},
};
use serde::{Deserialize, Serialize};

const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// Authored adjustments for the foliage shader's RG hemi-octahedral normal and B roughness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FoliageSurface {
    pub(crate) normal_roughness: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) vertex_lighting: Option<[f32; 4]>,
    pub(crate) flip_backface_normals: bool,
    pub(crate) disable_transmissive_shadows: bool,
}

#[expect(
    clippy::float_cmp,
    reason = "only the exact default normal and roughness can be omitted"
)]
pub(super) fn foliage(params: &Params<'_>) -> Result<Option<FoliageSurface>> {
    let vertex_ao = params.number("g_flVertexAmbientOcclusionAmount", 0.0)?;
    let height_gradient = params.number("g_flHeightGradientAmount", 0.0)?;
    let vertex_lighting = if vertex_ao != 0.0 || height_gradient != 0.0 {
        Some([
            vertex_ao,
            params.number("g_flVertexAmbientOcclusionPower", 1.0)?,
            height_gradient,
            params.number("g_flHeightGradientPower", 1.0)?,
        ])
    } else {
        None
    };
    let surface = FoliageSurface {
        vertex_lighting,
        normal_roughness: [
            params.number("g_fTextureNormalContrast", 1.0)?,
            params.number("g_fTextureRoughnessContrast", 1.0)?,
            params.number("g_fTextureRoughnessBrightness", 1.0)?,
        ],
        flip_backface_normals: !params.flag("F_DONT_FLIP_BACKFACE_NORMALS")?,
        disable_transmissive_shadows: params.flag("F_DISABLE_TRANSMISSIVE_SHADOWS")?,
    };
    Ok((surface.normal_roughness != [1.0; 3]
        || surface.vertex_lighting.is_some()
        || !surface.flip_backface_normals
        || surface.disable_transmissive_shadows)
        .then_some(surface))
}

fn layer(
    normal: Option<&str>,
    ao: Option<&str>,
    channel: OcclusionChannel,
    uv: Affine,
    set: u8,
) -> SurfaceLayer<String> {
    SurfaceLayer {
        normal_roughness: normal.map(str::to_owned),
        normal_uv: uv,
        normal_uv_set: set,
        occlusion: ao.map(str::to_owned),
        occlusion_channel: channel,
        occlusion_uv: uv,
        occlusion_uv_set: set,
    }
}

pub(super) fn layers(
    shader: &str,
    params: &Params<'_>,
    blend: Option<&Blend<String>>,
    [u, v]: [f32; 2],
    [offset_u, offset_v]: [f32; 2],
) -> Result<Vec<SurfaceLayer<String>>> {
    let base = [u, 0.0, offset_u, 0.0, v, offset_v];
    let mut layers = match shader {
        "csgo_environment" | "csgo_environment_blend" => environment(params, blend)?,
        "csgo_lightmappedgeneric" => lightmapped(params, blend)?,
        "csgo_simple_2way_blend" => two_way(params, blend, base)?,
        "csgo_static_overlay" if !params.flag("F_LIT")? => Vec::new(),
        "csgo_static_overlay" if params.flag("F_MATERIAL_REFERENCE")? => {
            vec![layer(
                params.texture("g_tNormal1")?,
                None,
                OcclusionChannel::R,
                base,
                1,
            )]
        }
        _ => vec![generic(shader, params, base)?],
    };
    if !layers
        .iter()
        .any(|layer| layer.normal_roughness.is_some() || layer.occlusion.is_some())
    {
        layers.clear();
    }
    Ok(layers)
}

fn environment(
    params: &Params<'_>,
    blend: Option<&Blend<String>>,
) -> Result<Vec<SurfaceLayer<String>>> {
    let slot = |k: usize, uv: Affine, set: u8| {
        let (ao, channel) = if k == 1 && params.flag("F_ALPHA_TEST")? {
            (format!("g_tHeight{k}"), OcclusionChannel::B)
        } else {
            (format!("g_tColor{k}"), OcclusionChannel::A)
        };
        Ok(layer(
            params.texture(&format!("g_tNormal{k}"))?,
            params.texture(&ao)?,
            channel,
            uv,
            set,
        ))
    };
    if let Some(Blend::Height { layers, .. }) = blend {
        layers
            .iter()
            .enumerate()
            .map(|(i, layer)| slot(i + 1, layer.params.uv, layer.params.uv_set))
            .collect()
    } else {
        // An unblended environment material's selected mesh UV is already the first stream.
        let set = u8::from(params.integer_or("g_nUVSet1", 1)? != 0);
        Ok(vec![slot(1, environment_transform(params, 1, set)?, set)?])
    }
}

fn mask_coordinates(blend: Option<&Blend<String>>, first: Affine) -> impl Iterator<Item = Affine> {
    let coords = if let Some(Blend::Mask {
        layer1_uv,
        layer2_uv,
        ..
    }) = blend
    {
        [Some(*layer1_uv), Some(*layer2_uv)]
    } else {
        [Some(first), None]
    };
    coords.into_iter().flatten()
}

fn lightmapped(
    params: &Params<'_>,
    blend: Option<&Blend<String>>,
) -> Result<Vec<SurfaceLayer<String>>> {
    let transformed = params.flag("F_TEXTURETRANSFORMS")?;
    let first = if transformed {
        named_transform(params, "Layer1TexCoord", Pivot::Secondary)?
    } else {
        IDENTITY
    };
    mask_coordinates(blend, first)
        .enumerate()
        .map(|(index, uv)| {
            let prefix = format!("Layer{}", index + 1);
            let mut slot = layer(
                params.texture(&format!("g_t{prefix}NormalRoughness"))?,
                params.texture(&format!("g_t{prefix}AmbientOcclusion"))?,
                OcclusionChannel::R,
                uv,
                1,
            );
            // Both normal transforms are relative to layer one's base coordinates.
            slot.normal_uv = if transformed {
                compose(
                    first,
                    named_transform(params, &format!("{prefix}NormalTexCoord"), Pivot::Secondary)?,
                )
            } else {
                first
            };
            Ok(slot)
        })
        .collect()
}

fn two_way(
    params: &Params<'_>,
    blend: Option<&Blend<String>>,
    base: Affine,
) -> Result<Vec<SurfaceLayer<String>>> {
    let has_ao = params.flag("F_ENABLE_AMBIENT_OCCLUSION")?;
    mask_coordinates(blend, base)
        .zip(["A", "B"])
        .map(|(uv, suffix)| {
            let ao = if has_ao {
                params.texture(&format!("g_tColor{suffix}"))?
            } else {
                None
            };
            Ok(layer(
                params.texture(&format!("g_tNormal{suffix}"))?,
                ao,
                OcclusionChannel::A,
                uv,
                1,
            ))
        })
        .collect()
}

fn generic(shader: &str, params: &Params<'_>, base: Affine) -> Result<SurfaceLayer<String>> {
    let mut slot = layer(
        params.texture("g_tNormal")?,
        params.texture("g_tAmbientOcclusion")?,
        OcclusionChannel::R,
        base,
        1,
    );
    if shader == "csgo_vertexlitgeneric" {
        slot.normal_uv = named_transform(params, "NormalTexCoord", Pivot::Secondary)?;
        slot.occlusion_uv = IDENTITY;
    }
    if slot.occlusion.is_some() {
        let secondary = match shader {
            "csgo_vertexlitgeneric" if params.flag("F_FORCE_UV2")? => true,
            "csgo_vertexlitgeneric" if params.flag("F_DECAL_TEXTURE")? => {
                params.integer_or("g_bUseSecondaryUvForAmbientOcclusion", 1)? != 0
            }
            "csgo_complex" if params.flag("F_SECONDARY_UV")? => {
                params.integer_or("g_bUseSecondaryUvForAmbientOcclusion", 1)? != 0
            }
            _ => false,
        };
        if secondary {
            slot.occlusion_uv_set = 2;
            slot.occlusion_uv = IDENTITY;
        }
    }
    Ok(slot)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::Kv3Value;

    #[test]
    fn reads_foliage_normal_and_roughness_controls_from_vmat() {
        let parameter = |name: &str, field: &str, value| {
            Kv3Value::Object(
                [
                    ("m_name".to_owned(), Kv3Value::String(name.to_owned())),
                    (field.to_owned(), value),
                ]
                .into(),
            )
        };
        let data = Kv3Value::Object(
            [
                (
                    "m_floatParams".to_owned(),
                    Kv3Value::Array(vec![
                        parameter(
                            "g_fTextureRoughnessBrightness",
                            "m_flValue",
                            Kv3Value::Float(1.511),
                        ),
                        parameter(
                            "g_fTextureRoughnessContrast",
                            "m_flValue",
                            Kv3Value::Float(1.242),
                        ),
                    ]),
                ),
                (
                    "m_intParams".to_owned(),
                    Kv3Value::Array(vec![
                        parameter(
                            "F_DONT_FLIP_BACKFACE_NORMALS",
                            "m_nValue",
                            Kv3Value::Integer(1),
                        ),
                        parameter(
                            "F_DISABLE_TRANSMISSIVE_SHADOWS",
                            "m_nValue",
                            Kv3Value::Integer(1),
                        ),
                    ]),
                ),
            ]
            .into(),
        );
        assert_eq!(
            foliage(&Params(&data)).unwrap(),
            Some(FoliageSurface {
                vertex_lighting: None,
                normal_roughness: [1.0, 1.242, 1.511],
                flip_backface_normals: false,
                disable_transmissive_shadows: true,
            })
        );
        assert_eq!(
            foliage(&Params(&Kv3Value::Object(BTreeMap::default()))).unwrap(),
            None
        );
    }
}
