use super::Params;
use crate::{
    AlphaMode, Kv3Value, SurfaceMaterial,
    map_scene::{OcclusionChannel, SurfaceLayer},
    material::srgb_to_linear,
};

/// Projected VMAT modes differ from the modes on already baked overlay meshes.
pub(in super::super) fn projected(
    data: &Kv3Value,
) -> Option<(SurfaceMaterial, Option<[f32; 2]>, f32)> {
    let shader = data.get("m_shaderName")?.string().ok()?;
    if !matches!(
        shader,
        "csgo_projected_decals.vfx" | "vr_projected_decals.vfx"
    ) {
        return None;
    }
    let params = Params(data);
    if params.integer("F_TRIPLANAR_MAPPING", 0) != 0 {
        return None;
    }
    let alpha = match params.integer("F_BLEND_MODE", 0) {
        0 => AlphaMode::Blend,
        1 => AlphaMode::Mod2x,
        2 => AlphaMode::Additive,
        3 => AlphaMode::Multiply,
        _ => return None,
    };
    let unlit = alpha != AlphaMode::Blend;
    let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let surface_layers = if unlit {
        Vec::new()
    } else {
        vec![SurfaceLayer {
            normal_roughness: (params.integer("F_NORMAL_MAP", 0) == 1)
                .then(|| params.texture("g_tNormal"))
                .flatten(),
            normal_uv: identity,
            normal_uv_set: 1,
            occlusion: params.texture("g_tAmbientOcclusion"),
            occlusion_channel: OcclusionChannel::R,
            occlusion_uv: identity,
            occlusion_uv_set: 1,
        }]
    };
    let tint = if alpha == AlphaMode::Additive {
        let [r, g, b, _] = params.vector("g_vEmissiveTint").unwrap_or([1.0; 4]);
        let scale = params.scalar("g_flEmissiveBrightness", 0.0).exp2();
        [r, g, b].map(|v| srgb_to_linear(v.max(0.0)) * scale)
    } else {
        [1.0; 3]
    };
    let cutoff = (params.integer("F_CUTOFF_ANGLE", 0) == 1).then(|| {
        let angle = params.scalar("g_flCutoffAngle", 60.0);
        let softness = params.scalar("g_flCutoffAngleSoftness", 5.0);
        let start = (angle + softness).min(180.0).to_radians().cos();
        let end = angle.to_radians().cos();
        [start, (end - start).max(1e-4).recip()]
    });
    let fade = params.scalar("g_flDecalZAlphaScale", 0.01).clamp(1e-4, 1.0);
    Some((
        SurfaceMaterial {
            wetness: None,
            shader: shader.trim_end_matches(".vfx").to_owned(),
            color_texture: Some(params.texture("g_tColor")?),
            tint,
            model_tint_amount: 1.0,
            tint_mask: None,
            surface_layers,
            alpha,
            opacity: 1.0,
            two_sided: false,
            dont_flip_backface_normals: false,
            no_shadow_cast: false,
            alpha_edge_strength: None,
            uv_model_scale_axes: [None; 2],
            two_texture: None,
            overlay: true,
            second_uv_set: false,
            uv_scale: [1.0; 2],
            uv_offset: [0.0; 2],
            unlit,
            scroll: [0.0; 2],
            animation: None,
            blend: None,
            color_adjust: Vec::new(),
            water: None,
            lift: 0.0,
        },
        cutoff,
        fade,
    ))
}
