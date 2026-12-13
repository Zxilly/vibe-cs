use super::textures::{Images, Kind, byte, linear};
use serde_json::{Value, json};
use vibe_cs_source_assets::{NativeAlphaMode, NativeBatch, NativeBlend, NativeMaterial};

fn water(m: &NativeMaterial) -> Option<Value> {
    let w = m.water.as_ref()?;
    Some(json!({
        "waveScale": w.wave_scale, "direction": w.direction, "speed": w.speed,
        "phaseOffset": w.phase_offset, "normalStrength": w.normal_strength,
        "frequencyWeights": w.frequency_weights, "sharpness": w.sharpness, "iterations": w.iterations,
        "reflectance": w.reflectance, "fresnelExponent": w.fresnel_exponent,
        "maxDepth": w.max_depth, "fogColor": w.fog_color, "fogStrength": w.fog_strength,
        "decayColor": w.decay_color, "decayStrength": w.decay_strength,
        "specularPower": w.specular_power, "roughness": w.roughness,
    }))
}

pub(super) fn describe(batch: &NativeBatch, m: &NativeMaterial, images: &mut Images) -> Value {
    let mut base = m.texture;
    let mut layer = None;
    let mut third = None;
    let mut mode = "base";
    let mut tones = vec![];
    let mut tint = [1.; 3];
    match &m.blend {
        Some(NativeBlend::Height {
            layers, color_tint, ..
        }) => {
            base = Some(layers[0].texture);
            layer = layers.get(1).map(|l| l.texture);
            third = layers.get(2).map(|l| l.texture);
            tones = layers.iter().map(|l| l.tinted).collect();
            tint = *color_tint;
            mode = "paint";
        }
        Some(NativeBlend::Mask {
            layer2,
            tint1,
            tint2,
            ..
        }) => {
            layer = Some(*layer2);
            mode = "paint";
            tones = [tint1, tint2]
                .map(|&[r, g, b]| [r, 0., 0., 0., 0., g, 0., 0., 0., 0., b, 0.])
                .to_vec();
        }
        Some(NativeBlend::Decal { texture, multiply }) => {
            layer = Some(*texture);
            mode = if *multiply { "decalMul" } else { "decal" };
        }
        None => {
            if let Some(glass) = m.glass {
                layer = glass.tint;
                mode = "glass";
            } else if let Some(water) = &m.water {
                tint = water.fog_color;
            }
        }
    }
    let alpha = match m.alpha {
        NativeAlphaMode::Cutout => "MASK",
        NativeAlphaMode::Opaque if m.glass.is_none() && !m.is_water => "OPAQUE",
        _ => "BLEND",
    };
    let opacity = if m.is_water {
        0.78
    } else {
        m.opacity.clamp(0., 1.)
    };
    let mut pbr = json!({"metallicFactor":m.metalness.clamp(0.,1.),
        "roughnessFactor":m.water.as_ref().map_or(if m.normal0.is_some(){1.}else{0.75},|w|w.roughness[0]).clamp(0.,1.),
        "baseColorFactor":[tint[0].clamp(0.,1.),tint[1].clamp(0.,1.),tint[2].clamp(0.,1.),opacity]});
    if let Some(i) = base {
        pbr["baseColorTexture"] = json!({"index":images.add(i,Kind::Color)});
    }
    let mut mat = json!({"name":m.shader,"alphaMode":alpha,"doubleSided":m.two_sided,
        "pbrMetallicRoughness":pbr,
        "extras":{"overlay":batch.overlay,"order":batch.order,"mode":mode,
            "alpha":format!("{:?}",m.alpha),"glass":m.glass.map(|g|g.opacity_range),"water":water(m),
            "noShadow":m.no_shadow_cast,"unlit":m.unlit,"specular":m.specular,
            "generic":matches!(m.shader.as_str(),"csgo_lightmappedgeneric"|"csgo_vertexlitgeneric"),
            "lightmap":batch.has_lightmap,"vertexLight":batch.has_vertex_light,
            "layer":layer.map(|i|images.add(i,Kind::Color)),"third":third.map(|i|images.add(i,Kind::Color)),
            "tones":tones,"metalAlpha":m.metalness_texture.is_some() && m.metalness_texture==base}});
    if alpha == "MASK" {
        mat["alphaCutoff"] = json!(0.5);
    }
    let (normal, ao) = channels(m);
    if let Some((i, ..)) = m.normal0 {
        mat["normalTexture"] = json!({"index":images.add(i,Kind::Normal),"texCoord":normal});
    }
    if let Some((i, _, _, channel)) = m.ao0 {
        mat["occlusionTexture"] =
            json!({"index":images.add(i,Kind::Channel(channel)),"texCoord":ao});
    }
    mat
}

pub(super) fn tint(m: &NativeMaterial, mut color: [u8; 4]) -> [u8; 4] {
    let amount = match &m.blend {
        Some(NativeBlend::Height {
            model_tint_amount, ..
        }) => *model_tint_amount,
        _ => m.glass.map_or(1., |g| g.model_tint_amount),
    };
    for channel in &mut color[..3] {
        *channel = byte(1. + amount * (linear(*channel) - 1.));
    }
    color
}

pub(super) struct Uvs {
    pub base: [f32; 2],
    pub normal: Option<[f32; 2]>,
    pub ao: Option<[f32; 2]>,
    pub layers: Option<[f32; 4]>,
}

// Many large batches sample all three maps at identical coordinates.
fn channels(m: &NativeMaterial) -> (u8, u8) {
    let identity = ([1., 0., 0., 0., 1., 0.], 1);
    let base = match &m.blend {
        Some(NativeBlend::Height { layers, .. }) => (layers[0].uv, layers[0].uv_set),
        Some(NativeBlend::Mask { layer1_uv, .. }) => (*layer1_uv, 1),
        _ => identity,
    };
    let normal = m.normal0.map_or(base, |(_, a, s)| (a, s));
    let ao = m.ao0.map_or(base, |(_, a, s, _)| (a, s));
    let n = if normal == base { 0 } else { 2 };
    (
        n,
        if ao == base {
            0
        } else if ao == normal || n == 0 {
            2
        } else {
            3
        },
    )
}

#[allow(clippy::many_single_char_names, reason = "Source XYZ and two UV pairs")]
pub(super) fn uvs(batch: &NativeBatch, i: usize, m: &NativeMaterial) -> Uvs {
    let mut uv = batch.uvs.get(i).copied().unwrap_or_default();
    let second = batch.uvs2.get(i).copied().unwrap_or(uv);
    if !matches!(
        m.blend,
        Some(NativeBlend::Height { .. } | NativeBlend::Mask { .. })
    ) {
        uv = std::array::from_fn(|k| uv[k] * m.uv_scale[k] + m.uv_offset[k]);
    }
    let affine = |a: [f32; 6], set: u8| {
        let [u, v] = match set {
            0 => {
                let [x, y, z] = batch.positions[i];
                let [nx, ny, nz] = batch.normals[i].map(f32::abs);
                (if nz >= nx.max(ny) {
                    [x, y]
                } else if nx >= ny {
                    [y, z]
                } else {
                    [x, z]
                })
                .map(|v| v / 64.)
            }
            2 => second,
            _ => uv,
        };
        [a[0] * u + a[1] * v + a[2], a[3] * u + a[4] * v + a[5]]
    };
    let (normal, ao) = channels(m);
    let mut out = Uvs {
        base: uv,
        normal: m
            .normal0
            .filter(|_| normal != 0)
            .map(|(_, a, s)| affine(a, s)),
        ao: m
            .ao0
            .filter(|_| ao != 0 && ao != normal)
            .map(|(_, a, s, _)| affine(a, s)),
        layers: None,
    };
    match &m.blend {
        Some(NativeBlend::Height { layers, .. }) => {
            let layer = |i: usize| affine(layers[i].uv, layers[i].uv_set);
            out.base = layer(0);
            if layers.len() > 1 {
                let [u, v] = layer(1);
                let [s, t] = if layers.len() > 2 { layer(2) } else { [0.; 2] };
                out.layers = Some([u, v, s, t]);
            }
        }
        Some(NativeBlend::Mask {
            layer1_uv,
            layer2_uv,
            ..
        }) => {
            out.base = affine(*layer1_uv, 1);
            let [u, v] = affine(*layer2_uv, 1);
            out.layers = Some([u, v, 0., 0.]);
        }
        Some(NativeBlend::Decal { .. }) => out.layers = Some([second[0], second[1], 0., 0.]),
        None => (),
    }
    out
}
