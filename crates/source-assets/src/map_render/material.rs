//! World surface response from CS2 VMAT parameters. The texture roles and
//! offsets follow `ValveResourceFormat`'s CS2 glass and 3-layer parallax shaders.
use serde::{Deserialize, Serialize};

use crate::{
    Kv3Value, Result, SurfaceMaterial,
    map_scene::{
        Affine, Blend, Detail, DetailMode, Glass, MapMaterialResponse, Parallax, ParallaxLayer,
    },
    material::{
        FoliageParams, Params as VmatParams, SelfIllumParams, TransmissiveParams,
        WaterFoamCausticsParams, water_foam_caustics,
    },
};

fn none<T>() -> Option<T> {
    None
}

/// Additional Source 2 material responses and their texture slots.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MapMaterialEffects<T> {
    pub(crate) self_illum: Option<SelfIllumParams<T>>,
    pub(crate) foliage: Option<FoliageParams<T>>,
    #[serde(default = "none", skip_serializing_if = "Option::is_none")]
    pub(crate) transmissive: Option<TransmissiveParams<T>>,
    pub(crate) water_foam_caustics: Option<WaterFoamCausticsParams<T>>,
}

impl MapMaterialEffects<String> {
    pub(crate) fn read(data: &Kv3Value, shader: &str) -> Result<Self> {
        let params = VmatParams(data);
        Ok(Self {
            self_illum: params.self_illum(shader)?,
            foliage: (shader == "csgo_foliage")
                .then(|| params.foliage())
                .transpose()?,
            transmissive: params.transmissive(shader)?,
            water_foam_caustics: (shader == "csgo_water_fancy")
                .then(|| water_foam_caustics(&params))
                .transpose()?,
        })
    }
}

pub(super) fn response(data: &Kv3Value, surface: &SurfaceMaterial) -> MapMaterialResponse<String> {
    let params = Params(data);
    let shader = surface.shader.as_str();
    MapMaterialResponse {
        effects: MapMaterialEffects::read(data, shader).unwrap_or_default(),
        metalness: params.scalar("g_flMetalness", 0.0).clamp(0.0, 1.0),
        reflectance: Some(params.scalar("g_flReflectance", 0.04).clamp(0.0, 1.0)),
        metalness_texture: params
            .get("m_intParams", "F_METALNESS_TEXTURE", "m_nValue")
            .is_some_and(|value| {
                value.integer().is_ok_and(|value| value != 0) || value.boolean().unwrap_or(false)
            }),
        glass: (shader == "csgo_glass").then(|| Glass {
            tint: params.texture("g_tGlassTintColor"),
            opacity_range: params
                .pair("g_flTranslucencyRemap", [0.0, 1.0])
                .map(|v| v.clamp(0.0, 1.0)),
            roughness: params.scalar("g_flRoughness", 0.1).clamp(0.0, 1.0),
        }),
        detail: detail(&params, surface),
        water_refraction_limit: surface
            .water
            .as_ref()
            .map(|_| params.scalar("g_flRefractionLimit", 0.1).max(0.0)),
        parallax: (shader == "csgo_simple_3layer_parallax")
            .then(|| parallax(&params))
            .flatten(),
    }
}

fn detail(params: &Params<'_>, surface: &SurfaceMaterial) -> Vec<Detail<String>> {
    if surface.unlit {
        return Vec::new();
    }
    if surface.shader == "csgo_lightmappedgeneric" {
        return lightmapped_detail(params, surface);
    }
    if matches!(
        surface.shader.as_str(),
        "csgo_environment" | "csgo_environment_blend"
    ) {
        if params.integer("F_DETAIL_NORMAL", 0) == 0 {
            return Vec::new();
        }
        let layers = match surface.blend.as_deref() {
            Some(Blend::Height { layers, .. }) => layers.len(),
            _ => 1,
        };
        return (0..u8::try_from(layers).expect("height blend layer count fits u8"))
            .filter_map(|layer| {
                let k = layer + 1;
                let requested_set = params.integer(&format!("g_nDetailUVSet{k}"), -1);
                let own_set = params.integer(&format!("g_nUVSet{k}"), 1);
                let uv_set = uv_set(if requested_set == -1 {
                    own_set
                } else {
                    requested_set
                });
                let mut uv = detail_transform(params, &k.to_string(), uv_set, true);
                let uv_set = if surface.second_uv_set && uv_set != 0 {
                    3 - uv_set
                } else {
                    uv_set
                };
                if requested_set == -1 && layers > 1 {
                    let [sx, sy] = params.pair(&format!("g_vTexCoordScale{k}"), [1.0; 2]);
                    for i in 0..3 {
                        uv[i] *= sx;
                        uv[i + 3] *= sy;
                    }
                }
                Some(Detail {
                    layer,
                    uv,
                    uv_set,
                    mask_uv_set: 1,
                    mode: DetailMode::Environment,
                    normal: Some(params.texture(&format!("g_tNormalDetail{k}"))?),
                    strength: params.scalar(&format!("g_fDetailTextureNormalContrast{k}"), 1.0),
                    color: None,
                    mask: None,
                    blend_factor: 1.0,
                    blend_to_full: 0.0,
                    gamma22: false,
                    tint: [1.0; 3],
                })
            })
            .collect();
    }
    let mode = match params.integer("F_DETAIL_TEXTURE", 0) {
        1 => DetailMode::Mod2x,
        2 => DetailMode::Overlay,
        3 => DetailMode::Normal,
        4 => DetailMode::OverlayNormal,
        _ => return Vec::new(),
    };
    let color = matches!(
        mode,
        DetailMode::Mod2x | DetailMode::Overlay | DetailMode::OverlayNormal
    )
    .then(|| params.texture("g_tDetail"))
    .flatten();
    let normal = matches!(mode, DetailMode::Normal | DetailMode::OverlayNormal)
        .then(|| {
            params
                .texture("g_tNormalDetail")
                .or_else(|| params.texture("g_tDetailNormal"))
        })
        .flatten();
    if color.is_none() && normal.is_none() {
        return Vec::new();
    }
    let second = |name| {
        if params.integer("F_SECONDARY_UV", 0) != 0
            && (params.integer(name, 1) != 0
                || surface.shader == "csgo_vertexlitgeneric"
                    && params.integer("F_FORCE_UV2", 0) != 0)
        {
            2
        } else {
            1
        }
    };
    let uv_set = if surface.second_uv_set {
        1
    } else {
        second("g_bUseSecondaryUvForDetailTexture")
    };
    vec![Detail {
        layer: 0,
        uv: detail_transform(params, "", uv_set, false),
        uv_set,
        mask_uv_set: if surface.second_uv_set {
            1
        } else {
            second("g_bUseSecondaryUvForDetailMask")
        },
        color,
        normal,
        mask: params.texture("g_tDetailMask"),
        mode,
        strength: params.scalar("g_flDetailNormalStrength", 1.0),
        blend_factor: params.scalar("g_flDetailBlendFactor", 1.0),
        blend_to_full: params.scalar("g_flDetailBlendToFull", 0.0),
        gamma22: surface.shader == "csgo_complex",
        tint: [1.0; 3],
    }]
}

/// Both lightmappedgeneric detail sheets tile the first layer's transformed
/// coordinates, with their colors and modulation strengths mixed separately.
fn lightmapped_detail(params: &Params<'_>, surface: &SurfaceMaterial) -> Vec<Detail<String>> {
    let feature = params.integer("F_DETAILTEXTURE", 0);
    if feature == 0 {
        return Vec::new();
    }
    let (uv, count) = if let Some(Blend::Mask { layer1_uv, .. }) = surface.blend.as_deref() {
        (*layer1_uv, if feature == 2 { 2 } else { 1 })
    } else {
        let [sx, sy] = surface.uv_scale;
        let [tx, ty] = surface.uv_offset;
        ([sx, 0.0, tx, 0.0, sy, ty], 1)
    };
    let mut details = Vec::with_capacity(usize::from(count));
    for layer in 0..count {
        let k = layer + 1;
        let Some(color) = params.texture(&format!("g_tLayer{k}Detail")) else {
            break;
        };
        let [sx, sy] = params.pair(&format!("g_vLayer{k}DetailScale"), [4.0; 2]);
        let [r, g, b, blend_factor] = params
            .vector(&format!("g_vLayer{k}DetailTintAndBlend"))
            .unwrap_or([1.0; 4]);
        details.push(Detail {
            layer,
            color: Some(color),
            normal: None,
            mask: None,
            mode: DetailMode::Lightmapped,
            uv: std::array::from_fn(|i| uv[i] * if i < 3 { sx } else { sy }),
            uv_set: 1,
            mask_uv_set: 1,
            strength: 1.0,
            blend_factor,
            blend_to_full: 0.0,
            gamma22: false,
            tint: [r, g, b],
        });
    }
    details
}

fn uv_set(value: i64) -> u8 {
    match value {
        0 => 0,
        2 => 2,
        _ => 1,
    }
}

fn detail_transform(params: &Params<'_>, suffix: &str, set: u8, environment: bool) -> Affine {
    let [sx, sy] = params.pair(&format!("g_vDetailTexCoordScale{suffix}"), [1.0; 2]);
    if set == 0 {
        return [sx, 0.0, 0.0, 0.0, sy, 0.0];
    }
    let degrees = params.scalar(&format!("g_flDetailTexCoordRotation{suffix}"), 0.0);
    let (sin, cos) = match degrees.rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        _ => degrees.to_radians().sin_cos(),
    };
    let [ox, oy] = params.pair(&format!("g_vDetailTexCoordOffset{suffix}"), [0.0; 2]);
    let [cx, cy] = if environment {
        params.pair(&format!("g_vDetailTexCoordCenter{suffix}"), [0.5; 2])
    } else {
        [0.0; 2]
    };
    [
        cos * sx,
        -sin * sy,
        cx + ox + sin * cy - cos * cx,
        sin * sx,
        cos * sy,
        cy + oy - sin * cx - cos * cy,
    ]
}

fn parallax(params: &Params<'_>) -> Option<Parallax<String>> {
    let layer = |index| {
        let scalar = |suffix| params.scalar(&format!("g_flLayer{index}{suffix}"), 0.0);
        let tint = params
            .vector(&format!("g_vLayer{index}EmissiveTint"))
            .unwrap_or([1.0; 4]);
        Some(ParallaxLayer {
            color: params.texture(&format!("g_tLayer{index}Color"))?,
            offset: scalar("Offset") / 1024.0,
            refraction: scalar("RefractionAmount"),
            blur: [scalar("RoughnessBlurMin"), scalar("RoughnessBlurMax")],
            emissive: [tint[0], tint[1], tint[2]]
                .map(|channel| channel.max(0.0) * scalar("EmissiveLevel").max(0.0)),
        })
    };
    Some(Parallax {
        mask: params.texture("g_tLayer0Mask")?,
        layers: [layer(1)?, layer(2)?],
        emissive_fresnel: params.scalar("g_flLayer2EmissiveFresnel", 0.0).max(0.0),
    })
}

/// Projected VMAT modes differ from the modes on already baked overlay meshes.
pub(super) fn projected(data: &Kv3Value) -> Option<(SurfaceMaterial, Option<[f32; 2]>, f32)> {
    use crate::{
        AlphaMode,
        map_scene::{OcclusionChannel, SurfaceLayer},
        material::srgb_to_linear,
    };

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

struct Params<'a>(&'a Kv3Value);

impl<'a> Params<'a> {
    fn get(&self, list: &str, name: &str, value: &str) -> Option<&'a Kv3Value> {
        self.0
            .get(list)?
            .array()
            .ok()?
            .iter()
            .find(|entry| entry.get("m_name").and_then(|key| key.string().ok()) == Some(name))?
            .get(value)
    }

    fn integer(&self, name: &str, default: i64) -> i64 {
        self.get("m_intParams", name, "m_nValue")
            .and_then(|value| {
                value
                    .integer()
                    .ok()
                    .or_else(|| value.boolean().ok().map(i64::from))
            })
            .unwrap_or(default)
    }

    fn texture(&self, name: &str) -> Option<String> {
        let path = self
            .get("m_textureParams", name, "m_pValue")?
            .string()
            .ok()?;
        (!path.is_empty()).then(|| path.replace('\\', "/"))
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "shader parameters are single precision"
    )]
    fn scalar(&self, name: &str, default: f32) -> f32 {
        self.get("m_floatParams", name, "m_flValue")
            .and_then(|value| value.float().ok())
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .unwrap_or(default)
    }

    fn vector(&self, name: &str) -> Option<[f32; 4]> {
        self.get("m_vectorParams", name, "m_value")?.vector().ok()
    }

    fn pair(&self, name: &str, default: [f32; 2]) -> [f32; 2] {
        self.vector(name).map_or(default, |[x, y, _, _]| [x, y])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cs2AssetStore, Resource, VpkArchive, decode_kv3};

    #[test]
    fn material_effects_default_to_absent() {
        let effects: MapMaterialEffects<String> = serde_json::from_str("{}").unwrap();
        assert_eq!(effects, MapMaterialEffects::default());
        let entry = |name: &str, field: &str, value| {
            Kv3Value::Array(vec![Kv3Value::Object(
                [
                    (String::from("m_name"), Kv3Value::String(name.into())),
                    (field.into(), value),
                ]
                .into(),
            )])
        };
        let read = |enabled, shader| {
            let data = Kv3Value::Object(
                [
                    (
                        "m_intParams".into(),
                        entry("F_SELF_ILLUM", "m_nValue", Kv3Value::Integer(enabled)),
                    ),
                    (
                        "m_textureParams".into(),
                        entry(
                            "g_tSelfIllumMask",
                            "m_pValue",
                            Kv3Value::String("mask.vtex".into()),
                        ),
                    ),
                ]
                .into(),
            );
            MapMaterialEffects::read(&data, shader).unwrap().self_illum
        };
        assert!(read(0, "csgo_complex").is_none());
        assert!(read(1, "csgo_static_overlay").is_none());
        let illumination = read(1, "csgo_vertexlitgeneric").unwrap();
        assert_eq!(illumination.mask_texture.as_deref(), Some("mask.vtex"));
        assert_eq!(illumination.tint, [1.0; 3]);
        assert_eq!(illumination.albedo_factor, 1.0);
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn extracts_material_effects_from_installed_vpk() {
        let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
        let store = Cs2AssetStore::open(root).unwrap();
        let game = store.package().unwrap();
        let mirage = VpkArchive::open(store.map_package_path("de_mirage").unwrap()).unwrap();
        let anubis = VpkArchive::open(store.map_package_path("de_anubis").unwrap()).unwrap();
        let read = |path: &str, packages: &[&VpkArchive]| {
            let name = path.strip_suffix("_c").unwrap();
            let bytes = crate::read_compiled_resource(packages, name).unwrap();
            let data = decode_kv3(
                Resource::parse(&bytes)
                    .unwrap()
                    .required(*b"DATA")
                    .unwrap()
                    .data,
            )
            .unwrap();
            let shader = data.field("m_shaderName").unwrap().string().unwrap();
            MapMaterialEffects::read(&data, shader.trim_end_matches(".vfx")).unwrap()
        };
        let has_texture = |path: &Option<String>, packages: &[&VpkArchive]| {
            let compiled = format!("{}_c", path.as_ref().expect("VMAT texture path"));
            assert!(
                packages
                    .iter()
                    .any(|package| package.entry(&compiled).unwrap().is_some()),
                "{compiled}"
            );
        };
        for path in [
            "materials/models/props_lighting/light_shop.vmat_c",
            "materials/models/props_interiors/tvebstest.vmat_c",
        ] {
            let effects = read(path, &[&mirage, &game]).self_illum.unwrap();
            has_texture(&effects.mask_texture, &[&mirage, &game]);
            assert!(effects.scale > 0.0);
            println!("{path}: {effects:?}");
        }
        let tarp_path = "materials/models/props/de_mirage/bomb_site_tarp/bomb_site_tarp.vmat_c";
        let tarp_effects = read(tarp_path, &[&mirage, &game]);
        let tarp = tarp_effects.transmissive.unwrap();
        assert!(tarp.use_albedo);
        has_texture(&tarp.texture, &[&mirage, &game]);
        println!("{tarp_path}: {tarp:?}");

        let cloth_path = "materials/models/props/de_mirage/hanging_cloth_a/hanging_cloth_a.vmat_c";
        let cloth = read(cloth_path, &[&mirage, &game]).transmissive.unwrap();
        assert!(cloth.use_albedo || cloth.texture.is_some());
        println!("{cloth_path}: {cloth:?}");

        let palm_path = "materials/anubis/models/foliage/palm_frond.vmat_c";
        let palm_effects = read(palm_path, &[&anubis, &game]);
        let palm = palm_effects.foliage.unwrap();
        let palm_transmissive = palm_effects.transmissive.unwrap();
        assert!(!palm_transmissive.use_albedo);
        assert!(matches!(
            palm.wind,
            Some(crate::material::FoliageWind::Sway { .. })
        ));
        has_texture(&palm.noise_map, &[&anubis, &game]);
        has_texture(&palm_transmissive.texture, &[&anubis, &game]);
        println!("{palm_path}: {palm:?}");

        let path = "materials/anubis/anubis_water_canal.vmat_c";
        let water = read(path, &[&anubis, &game]).water_foam_caustics.unwrap();
        assert!(water.caustics_enabled);
        assert_eq!(water.caustics_strength, 7.0);
        assert!(water.foam_scale > 0.0 && water.foam_depth > 0.0);
        has_texture(&water.foam_texture, &[&anubis, &game]);
        has_texture(&water.debris_normal_texture, &[&anubis, &game]);
        println!("{path}: {water:?}");
    }
}
