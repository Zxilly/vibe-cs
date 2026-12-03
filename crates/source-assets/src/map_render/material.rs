//! World surface response from CS2 VMAT parameters. The texture roles and
//! offsets follow ValveResourceFormat's CS2 glass and 3-layer parallax shaders.
use crate::{
    Kv3Value,
    map_scene::{Glass, MapMaterialResponse, Parallax, ParallaxLayer},
};

pub(super) fn response(data: &Kv3Value, shader: &str) -> MapMaterialResponse<String> {
    let params = Params(data);
    MapMaterialResponse {
        metalness: params.scalar("g_flMetalness", 0.0).clamp(0.0, 1.0),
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
        parallax: (shader == "csgo_simple_3layer_parallax")
            .then(|| parallax(&params))
            .flatten(),
    }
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
