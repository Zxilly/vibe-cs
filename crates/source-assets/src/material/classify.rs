use crate::{
    Kv3Value, Result, SourceAssetError,
    map_scene::{Animation, Blend},
};

use super::{
    AlphaMode, Params, ResolvedMaterial, SkipReason, SurfaceMaterial, blend, srgb_to_linear,
    surface, water, wetness,
};

/// How to draw a draw call's material, such as `materials/a/b.vmat`: `data` is
/// its `DATA` tree, `None` when it is not installed.
pub(crate) fn resolve(name: &str, data: Option<&Kv3Value>) -> Result<ResolvedMaterial> {
    match data {
        Some(data) => classify(data),
        // Maps name some editor-only materials that the game does not ship.
        None if name.starts_with("materials/tools/") => {
            Ok(ResolvedMaterial::Skip(SkipReason::Tool))
        }
        None => Ok(ResolvedMaterial::Skip(SkipReason::NotInstalled)),
    }
}

pub(super) fn classify(data: &Kv3Value) -> Result<ResolvedMaterial> {
    let name = data.field("m_shaderName")?.string()?;
    let shader = name.strip_suffix(".vfx").unwrap_or(name);
    let params = Params(data);
    if let Some(reason) = skip_reason(shader, &params)? {
        return Ok(ResolvedMaterial::Skip(reason));
    }
    if shader == "csgo_water_fancy" || (shader == "csgo_water" && params.flag("F_FLOW_NORMALS")?) {
        return water_surface(shader, &params)
            .map(Box::new)
            .map(ResolvedMaterial::Surface);
    }

    let animation = if params.flag("F_TEXTURE_ANIMATION")? {
        match animation(&params)? {
            Some(animation) => Some(animation),
            None => return Ok(ResolvedMaterial::Skip(SkipReason::Animated)),
        }
    } else {
        None
    };
    // An atlas cell cannot be laid out like a blend layer.
    let (blend, color_adjust) = match animation {
        None => blend::blend(shader, &params)?.unzip(),
        Some(_) => (None, None),
    };
    // These carry their own complete transforms of the raw coordinate set.
    let layered = matches!(blend, Some(Blend::Height { .. } | Blend::Mask { .. }));

    let alpha = alpha_mode(shader, &params)?;
    let alpha_edge_strength = if matches!(alpha, AlphaMode::Cutout { .. }) {
        params
            .float("g_flAntiAliasedEdgeStrength1")?
            .or(params.float("g_flAntiAliasedEdgeStrength")?)
    } else {
        None
    };
    let axis = |name| -> Result<Option<usize>> {
        Ok(match params.integer_or(name, 0)? {
            1 => Some(0),
            2 => Some(1),
            3 => Some(2),
            _ => None,
        })
    };
    let uv_model_scale_axes = if shader == "csgo_environment" {
        [
            axis("g_nScaleTexCoordUByModelScaleAxis")?,
            axis("g_nScaleTexCoordVByModelScaleAxis")?,
        ]
    } else {
        [None; 2]
    };
    let opacity = match alpha {
        AlphaMode::Opaque | AlphaMode::Cutout { .. } => 1.0,
        _ => params.float("g_flOpacityScale")?.unwrap_or(1.0),
    };
    let color_texture = match &blend {
        Some(Blend::Height { layers, .. }) => layers.first().map(|layer| layer.texture.clone()),
        _ => color_texture(shader, &params)?,
    };
    let (uv_scale, uv_offset) = if layered {
        ([1.0; 2], [0.0; 2])
    } else {
        uv_transform(shader, &params)?
    };
    let environment_model_tint =
        shader != "csgo_environment" || params.integer_or("g_bModelTint1", 1)? != 0;
    let model_tint_amount =
        if params.flag("F_NOTINT")? || shader == "csgo_glass" || !environment_model_tint {
            0.0
        } else {
            params.float("g_flModelTintAmount")?.unwrap_or(1.0)
        };
    let scroll = match shader {
        "csgo_complex"
        | "csgo_vertexlitgeneric"
        | "csgo_static_overlay"
        | "csgo_unlitgeneric"
        | "csgo_foliage"
            if blend.is_none() =>
        {
            params.pair("g_vTexCoordScrollSpeed", 0.0)?
        }
        _ => [0.0; 2],
    };
    let tint_mask = match blend {
        Some(Blend::Height { .. }) => None,
        _ => tint_mask(shader, &params)?,
    };

    // An overlay is lit only with F_LIT, whatever its blend mode (VRF
    // csgo_static_overlay: RenderUnlitSurface otherwise).
    let unlit = matches!(
        shader,
        "csgo_unlitgeneric" | "csgo_effects" | "csgo_black_unlit"
    ) || (shader == "csgo_static_overlay" && !params.flag("F_LIT")?)
        || matches!(
            alpha,
            AlphaMode::Additive | AlphaMode::Multiply | AlphaMode::Mod2x
        );
    let surface_layers = if unlit {
        Vec::new()
    } else {
        surface::layers(shader, &params, blend.as_ref(), uv_scale, uv_offset)?
    };
    let two_sided = params.flag("F_RENDER_BACKFACES")?;
    Ok(ResolvedMaterial::Surface(Box::new(SurfaceMaterial {
        surface_layers,
        tint: tint(shader, &params, layered)?,
        shader: shader.to_owned(),
        color_texture,
        model_tint_amount,
        tint_mask,
        second_uv_set: blend.is_none()
            && matches!(shader, "csgo_environment" | "csgo_environment_blend")
            && params.integer("m_intParams", "g_nUVSet1")? == 2,
        alpha,
        opacity,
        two_sided,
        dont_flip_backface_normals: two_sided && params.flag("F_DONT_FLIP_BACKFACE_NORMALS")?,
        no_shadow_cast: params.flag("F_DO_NOT_CAST_SHADOWS")?,
        alpha_edge_strength,
        uv_model_scale_axes,
        two_texture: if shader == "csgo_unlitgeneric" && params.flag("F_TWOTEXTURE")? {
            blend::two_texture(&params)?
        } else {
            None
        },
        overlay: matches!(shader, "csgo_static_overlay" | "csgo_decalmodulate")
            || params.flag("F_OVERLAY")?
            || params.flag("F_DEPTH_BIAS")?
            || params.flag("F_DEPTHBIAS")?,
        uv_scale,
        uv_offset,
        // These shaders include no lighting; the other modes act on pixels that
        // are lit already.
        unlit,
        scroll,
        animation,
        wetness: wetness::decode(shader, &params, blend.as_ref())?,
        blend: blend.map(Box::new),
        color_adjust: color_adjust.unwrap_or_default(),
        water: None,
        lift: 0.0,
    })))
}

/// Water has no base colour: its shading computes the colour.
fn water_surface(shader: &str, params: &Params<'_>) -> Result<SurfaceMaterial> {
    let (water, lift) = water::water(params)?;
    Ok(SurfaceMaterial {
        shader: shader.to_owned(),
        color_texture: None,
        surface_layers: Vec::new(),
        tint: [1.0; 3],
        model_tint_amount: 0.0,
        tint_mask: None,
        alpha: AlphaMode::Blend,
        opacity: 1.0,
        two_sided: false,
        dont_flip_backface_normals: false,
        no_shadow_cast: false,
        alpha_edge_strength: None,
        uv_model_scale_axes: [None; 2],
        two_texture: None,
        overlay: false,
        second_uv_set: false,
        uv_scale: [1.0; 2],
        uv_offset: [0.0; 2],
        unlit: false,
        scroll: [0.0; 2],
        animation: None,
        blend: None,
        color_adjust: Vec::new(),
        water: Some(Box::new(water)),
        wetness: None,
        lift,
    })
}

/// The atlas a material steps through, `None` when it is stepped in a way that
/// is not read or its numbers make no sense.
fn animation(params: &Params<'_>) -> Result<Option<Animation>> {
    if params.integer("m_intParams", "F_TEXTURE_ANIMATION_MODE")? != 0 {
        return Ok(None);
    }
    let size = params.pair("g_vAnimationGrid", 1.0)?;
    if !size
        .iter()
        .all(|&edge| (1.0..=4096.0).contains(&edge) && edge.fract() == 0.0)
    {
        return Ok(None);
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be small whole numbers"
    )]
    let grid = size.map(|edge| edge as u32);
    let frames = u32::try_from(params.integer_or("g_nNumAnimationCells", 1)?)
        .ok()
        .filter(|&frames| frames >= 1 && frames <= grid[0] * grid[1]);
    let frame_seconds = params.float("g_flAnimationTimePerFrame")?.unwrap_or(0.1);
    let offset_seconds = params.float("g_flAnimationTimeOffset")?.unwrap_or(0.0);
    Ok(frames
        .filter(|_| frame_seconds > 0.0)
        .map(|frames| Animation {
            grid,
            frames,
            frame_seconds,
            offset_seconds,
        }))
}

fn skip_reason(shader: &str, params: &Params<'_>) -> Result<Option<SkipReason>> {
    Ok(if matches!(shader, "sky" | "sky_occluder") {
        Some(SkipReason::Sky)
    } else if params.attribute("tools.toolsmaterial")? {
        Some(SkipReason::Tool)
    } else if params.flag("F_DEPTH_FEATHER")? {
        Some(SkipReason::DepthFeather)
    } else {
        None
    })
}

/// Only the shader switches decide: an alpha test reference is also stored on
/// materials that do not test, and opaque colour textures carry other data in
/// their alpha.
fn alpha_mode(shader: &str, params: &Params<'_>) -> Result<AlphaMode> {
    if shader == "csgo_decalmodulate" {
        return Ok(AlphaMode::Mod2x);
    }
    let cutout = || -> Result<AlphaMode> {
        let reference = match params.float("g_flAlphaTestReference")? {
            Some(reference) => reference,
            None => params.float("g_flAlphaTestReference1")?.unwrap_or(0.5),
        };
        Ok(AlphaMode::Cutout { reference })
    };
    if matches!(shader, "csgo_static_overlay" | "csgo_unlitgeneric") {
        match params.integer("m_intParams", "F_BLEND_MODE")? {
            0 => {}
            1 => return Ok(AlphaMode::Blend),
            2 => return cutout(),
            3 => return Ok(AlphaMode::Mod2x),
            4 => return Ok(AlphaMode::Additive),
            5 => return Ok(AlphaMode::Multiply),
            // The overlay shader's mode 6 fades towards black and blends to
            // the same result as multiplying.
            6 if shader == "csgo_static_overlay" => return Ok(AlphaMode::Multiply),
            mode => {
                return Err(SourceAssetError::InvalidKv3(format!(
                    "unsupported blend mode {mode} of shader {shader}"
                )));
            }
        }
    }
    if shader == "csgo_glass" && params.flag("F_OPAQUE_CUBEMAP_REFRACTION")? {
        return Ok(AlphaMode::Opaque);
    }
    Ok(if params.flag("F_ADDITIVE_BLEND")? {
        AlphaMode::Additive
    } else if matches!(shader, "csgo_glass" | "csgo_effects") || params.flag("F_TRANSLUCENT")? {
        AlphaMode::Blend
    } else if params.flag("F_ALPHA_TEST")? {
        cutout()?
    } else {
        AlphaMode::Opaque
    })
}

fn color_texture(shader: &str, params: &Params<'_>) -> Result<Option<String>> {
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return Ok(None),
        // The pane itself is the dust layer; its tint texture only colours the
        // light passing through.
        "csgo_glass" => &["g_tGlassDust"],
        // Blend shaders number or letter their layers.
        _ => &["g_tColor", "g_tColor1", "g_tColorA"],
    };
    for name in names {
        if let Some(path) = params.texture(name)? {
            return Ok(Some(path.to_owned()));
        }
    }
    Err(SourceAssetError::InvalidKv3(format!(
        "shader {shader} material names no known base colour texture"
    )))
}

fn tint_mask(shader: &str, params: &Params<'_>) -> Result<Option<String>> {
    // On overlays, vertex paint takes the place of the masked tint.
    let painted = shader == "csgo_static_overlay" && params.flag("F_PAINT_VERTEX_COLORS")?;
    if painted || !params.flag("F_TINT_MASK")? {
        return Ok(None);
    }
    Ok(params.texture("g_tTintMask")?.map(str::to_owned))
}

/// `layered` blends carry their layer tints themselves.
fn tint(shader: &str, params: &Params<'_>, layered: bool) -> Result<[f32; 3]> {
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return Ok([0.0; 3]),
        // Vertex tint applies to transmitted light, not to the dust.
        "csgo_glass" => &[],
        "csgo_lightmappedgeneric" if !layered => &["g_vColorTint", "g_vLayer1Tint"],
        _ => &["g_vColorTint"],
    };
    let mut tint = [1.0_f32; 3];
    for name in names {
        if let Some(value) = params.vector(name)? {
            for (channel, encoded) in tint.iter_mut().zip(value) {
                *channel *= srgb_to_linear(encoded.max(0.0));
            }
        }
    }
    Ok(tint)
}

fn uv_transform(shader: &str, params: &Params<'_>) -> Result<([f32; 2], [f32; 2])> {
    let pair = |name: &str, default: f32| params.pair(name, default);
    Ok(match shader {
        "csgo_environment" | "csgo_environment_blend" => (
            pair("g_vTexCoordScale1", 1.0)?,
            pair("g_vTexCoordOffset1", 0.0)?,
        ),
        "csgo_lightmappedgeneric" => {
            if params.flag("F_TEXTURETRANSFORMS")? {
                let scale = pair("g_vLayer1TexCoordScale", 1.0)?;
                let offset = pair("g_vLayer1TexCoordOffset", 0.0)?;
                // This shader scales about a centre point.
                let center = pair("g_vLayer1TexCoordCenter", 0.5)?;
                (
                    scale,
                    std::array::from_fn(|axis| offset[axis] + center[axis] * (1.0 - scale[axis])),
                )
            } else {
                ([1.0; 2], [0.0; 2])
            }
        }
        _ => (
            pair("g_vTexCoordScale", 1.0)?,
            pair("g_vTexCoordOffset", 0.0)?,
        ),
    })
}
