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

const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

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
