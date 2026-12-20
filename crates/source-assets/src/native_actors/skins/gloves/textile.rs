//! The four textile layers and independent tint IDs in the glove compositor.
//! Layer IDs select fabrics. Tint IDs select a colour or the rolled pattern.

use super::{
    Image, Params, Result, Source, SourceAssetError, Value, byte, decode_normal, encode_normal,
    integer, lerp, linear_to_srgb, luma, max_channel, mix, normalize, smoothstep, srgb_to_linear,
    tone, vector,
};

type Rgb = [f32; 3];
type Rgba = [f32; 4];

struct Fabric {
    colour: Image,
    properties: Image,
    normal: Image,
    tint: Rgb,
    brightness: f32,
    contrast: f32,
    saturation: f32,
}

struct Layer {
    surface: Fabric,
    substrate: Fabric,
    scale: [f32; 2],
    offset: [f32; 2],
    damage: Image,
    damage_scale: f32,
    damage_range: [f32; 2],
    softness: f32,
    substrate_tint: f32,
}

struct Transform {
    scale: [f32; 2],
    center: [f32; 2],
    offset: [f32; 2],
    rotation: (f32, f32),
}

/// The compositor samples discrete IDs. A straight edge keeps the centre
/// colour, while a corner uses the shader's asymmetric nine-tap kernel.
fn tint_coverage(ids: &Image, u: f32, v: f32) -> [f32; 8] {
    let [dx, dy] = ids.texel_size();
    let sample = |x, y| integer((ids.nearest(x, y)[0] * 7.).ceil());
    let taps = [v - dy, v, v + dy].map(|y| [u - dx, u, u + dx].map(|x| sample(x, y)));
    std::array::from_fn(|id| {
        let [[nw, north, ne], [west, centre, east], [sw, south, se]] =
            taps.map(|row| row.map(|t| u8::from(t == id)));
        if (north == centre && south == centre) || (west == centre && east == centre) {
            return f32::from(centre);
        }
        f32::from(nw + ne + sw + se + 3 * (ne + west + east + south) + 16 * centre) / 32.
    })
}

impl Transform {
    fn read(params: &Params, name: &str) -> Self {
        Self {
            scale: vector(params, &format!("g_v{name}TexCoordScale"), [1.; 2]),
            center: vector(params, &format!("g_v{name}TexCoordCenter"), [0.5; 2]),
            offset: vector(params, &format!("g_v{name}TexCoordOffset"), [0.; 2]),
            rotation: vector(params, &format!("g_f{name}TexCoordRotation"), [0.])[0]
                .to_radians()
                .sin_cos(),
        }
    }

    fn uv(&self, u: f32, v: f32) -> [f32; 2] {
        let [cx, cy] = self.center;
        let (sin, cos) = self.rotation;
        let x = (u - cx) * self.scale[0];
        let y = (v - cy) * self.scale[1];
        [
            cx + x * cos - y * sin + self.offset[0],
            cy + x * sin + y * cos + self.offset[1],
        ]
    }
}

pub(super) struct TextileGlove {
    layer_id: Image,
    tint_id: Option<Image>,
    palette: [Rgba; 8],
    patterned: [bool; 8],
    pattern: Option<Image>,
    pattern_transform: Transform,
    flip: bool,
    damage_transform: Transform,
    object: Image,
    normal: Image,
    layers: [Layer; 4],
    wear: f32,
}

impl TextileGlove {
    pub(super) fn read(
        source: &impl Source,
        params: &Params,
        wear: f32,
        edge: u32,
    ) -> Result<Self> {
        let scalar = |key: &str, default| vector(params, key, [default])[0];
        let texture = |key: &str| {
            let path = params.get(key).and_then(Value::text).ok_or_else(|| {
                SourceAssetError::InvalidKv3(format!("glove material missing {key}"))
            })?;
            source.texture(path, edge)
        };
        let layer = |i: u8| -> Result<Layer> {
            let fabric = |kind: &str| -> Result<Fabric> {
                Ok(Fabric {
                    colour: texture(&format!("g_t{kind}{i}"))?,
                    properties: texture(&format!("g_t{kind}Properties{i}"))?,
                    normal: texture(&format!("g_t{kind}Normal{i}"))?,
                    tint: vector(params, &format!("g_v{kind}ColorTint{i}"), [1.; 3]),
                    brightness: scalar(&format!("g_f{kind}ColorBrightness{i}"), 1.),
                    contrast: scalar(&format!("g_f{kind}ColorContrast{i}"), 1.),
                    saturation: scalar(&format!("g_f{kind}ColorSaturation{i}"), 1.),
                })
            };
            Ok(Layer {
                surface: fabric("Surface")?,
                substrate: fabric("Substrate")?,
                scale: vector(params, &format!("g_vUvScale{i}"), [1.; 2]),
                offset: vector(params, &format!("g_vUvOffset{i}"), [0.; 2]),
                damage: texture(&format!("g_tDamage{i}"))?,
                damage_scale: scalar(&format!("g_fDamageUvScale{i}"), 1.),
                damage_range: vector(params, &format!("g_vDamageMinMax{i}"), [0., 1.]),
                softness: scalar(&format!("g_fDamageHeightBlendSoftness{i}"), 0.01),
                // The shader multiplies tint alpha by this value directly.
                substrate_tint: scalar(&format!("g_fSubstrateCompositeColorTranslucency{i}"), 1.),
            })
        };
        Ok(Self {
            layer_id: texture("g_tLayerId")?,
            tint_id: (scalar("F_TINT_ID", 0.) != 0.)
                .then(|| texture("g_tTintId"))
                .transpose()?,
            palette: std::array::from_fn(|i| {
                vector(params, &format!("g_vId{}Color", i + 1), [1.; 4])
            }),
            patterned: std::array::from_fn(|i| scalar(&format!("g_bId{}Pattern", i + 1), 0.) != 0.),
            pattern: (scalar("F_PATTERN", 0.) != 0.)
                .then(|| texture("g_tPattern"))
                .transpose()?,
            pattern_transform: Transform::read(params, "Pattern"),
            flip: scalar("g_bFlipFixup", 0.) != 0.,
            damage_transform: Transform::read(params, "Damage"),
            object: texture("g_tObjectProperties")?,
            normal: texture("g_tNormal")?,
            layers: [layer(1)?, layer(2)?, layer(3)?, layer(4)?],
            wear,
        })
    }

    fn tint(&self, u: f32, v: f32) -> Rgba {
        let (tint, pattern_weight) = self.tint_id.as_ref().map_or(([1., 1., 1., 0.], 1.), |ids| {
            let mut tint = [0.; 4];
            let mut pattern = 0.;
            for (i, weight) in tint_coverage(ids, u, v).into_iter().enumerate() {
                if self.patterned[i] {
                    pattern += weight;
                }
                let [red, green, blue, alpha] = self.palette[i];
                for (dst, value) in tint.iter_mut().zip([red, green, blue, 1.]) {
                    *dst += weight * alpha * value;
                }
            }
            let [red, green, blue, alpha] = tint;
            let rgb = if alpha > 0. {
                [red / alpha, green / alpha, blue / alpha]
            } else {
                [1.; 3]
            };
            ([rgb[0], rgb[1], rgb[2], alpha], pattern)
        });
        let [red, green, blue, opacity] = tint;
        let colour = [red, green, blue].map(srgb_to_linear);
        if let Some(pattern) = &self.pattern
            && pattern_weight > 0.
        {
            let [x, y] = self.pattern_transform.uv(if self.flip { -u } else { u }, v);
            let [pr, pg, pb, alpha] = pattern.sample_srgb(x, y, [false; 2]);
            let weight = pattern_weight * alpha;
            let influence = if opacity > 0. {
                (alpha / opacity).min(1.)
            } else {
                1.
            };
            let [red, green, blue] = mix(colour, [pr, pg, pb], weight * influence);
            return [red, green, blue, opacity.max(alpha * weight)];
        }
        [colour[0], colour[1], colour[2], opacity]
    }

    pub(super) fn sample(&self, u: f32, v: f32) -> ([u8; 4], [u8; 4], [u8; 4]) {
        let [red, green, blue, _] = self.layer_id.sample(u, v);
        let sum = red + green + blue;
        let weights = [red, green, blue, (1. - sum).max(0.)].map(|v| v / sum.max(1.));
        let tint = self.tint(u, v);
        let [occlusion, wear_mask, _, _] = self.object.sample(u, v);
        let [du, dv] = self.damage_transform.uv(u, v);
        let [nx, ny, _, _] = self.normal.sample(u, v);
        let mut normal = decode_normal([nx, ny]);
        let mut colour = [0.; 3];
        let mut surface = [0.; 4];
        for (weight, layer) in weights.into_iter().zip(&self.layers) {
            if weight == 0. {
                continue;
            }
            let x = u * layer.scale[0] + layer.offset[0];
            let y = v * layer.scale[1] + layer.offset[1];
            let damage = layer
                .damage
                .sample(du * layer.damage_scale, dv * layer.damage_scale)[0];
            let top = layer.surface.properties.sample(x, y);
            let base = layer.substrate.properties.sample(x, y);
            let [lo, hi] = layer.damage_range;
            let height = 2. - lerp(lo, hi, self.wear) - damage - wear_mask - base[3];
            let visible = smoothstep(
                -layer.softness,
                layer.softness,
                height * (top[3] - base[3]) / layer.softness.max(f32::EPSILON),
            );
            for (fabric, properties, fraction, opacity) in [
                (&layer.surface, top, visible, 1.),
                (&layer.substrate, base, 1. - visible, layer.substrate_tint),
            ] {
                let contribution = weight * fraction;
                if contribution == 0. {
                    continue;
                }
                let rgb = fabric.paint(x, y, tint, opacity, properties[1]);
                for (dst, value) in colour.iter_mut().zip(rgb) {
                    *dst += contribution * value;
                }
                let [roughness, detail_y, _, detail_x] = fabric.normal.sample(x, y);
                let detail = decode_normal([detail_x, detail_y]);
                normal[0] += contribution * detail[0];
                normal[1] += contribution * detail[1];
                let [ao, metal, cloth, _] = properties;
                for (dst, value) in
                    surface
                        .iter_mut()
                        .zip([roughness, metal, occlusion * ao, cloth * (1. - metal)])
                {
                    *dst += contribution * value;
                }
            }
        }
        let [red, green, blue] = colour.map(linear_to_srgb);
        (
            [red, green, blue, surface[1]].map(byte),
            surface.map(byte),
            encode_normal(normalize(normal)),
        )
    }
}

impl Fabric {
    fn paint(
        &self,
        tex_u: f32,
        tex_v: f32,
        [r, g, b, alpha]: Rgba,
        opacity: f32,
        metal: f32,
    ) -> Rgb {
        let [red, green, blue, mask] = self.colour.sample_srgb(tex_u, tex_v, [false; 2]);
        let raw = [red, green, blue];
        let adjusted = mix([luma(raw); 3], raw, self.saturation);
        let rgb: Rgb = std::array::from_fn(|i| {
            ((adjusted[i] - 0.5) * self.contrast + 0.5) * self.brightness * self.tint[i]
        });
        let tint = [r, g, b];
        let luminance = luma(tint);
        if luminance <= 0. {
            return mix(raw, rgb, mask);
        }
        let lightness = (0.3 * rgb[0] + 0.59 * rgb[1] + 0.11 * rgb[2]).max(0.001);
        let gain = (1. + 4. * (luminance - 0.5)).clamp(
            lerp(0.03, 0.134, metal) / lightness,
            lerp(0.9, 0.98, metal) / lightness,
        );
        let saturation = 1. - r.min(g).min(b) / max_channel(tint);
        let painted = tone(
            rgb.map(|c| c * lerp(1., gain, alpha * opacity)),
            tint,
            luminance,
            saturation * alpha * opacity,
        );
        mix(raw, painted, mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glove_textiles_preserve_untinted_and_masked_fibres() {
        let fabric = Fabric {
            colour: Image::rgba8(2, 1, vec![128, 128, 128, 255, 128, 128, 128, 0]),
            properties: Image::rgba8(1, 1, vec![0; 4]),
            normal: Image::rgba8(1, 1, vec![0; 4]),
            tint: [1.; 3],
            brightness: 1.,
            contrast: 1.,
            saturation: 1.,
        };
        let grey = srgb_to_linear(128. / 255.);
        let blue = [0., 0., 1., 1.];
        for sample in [
            fabric.paint(0.25, 0.5, [0., 0., 0., 1.], 1., 0.),
            fabric.paint(0.25, 0.5, blue, 0., 0.),
            fabric.paint(0.75, 0.5, blue, 1., 0.),
        ] {
            assert!(sample.into_iter().all(|c| (c - grey).abs() < 1e-6));
        }
        let [r, g, b] = fabric.paint(0.25, 0.5, blue, 1., 0.);
        assert!(b > r && b > g);
    }

    #[test]
    fn glove_tint_ids_keep_straight_edges_and_filter_corners() {
        let coverage = |ids: [u8; 9]| {
            let pixels = ids.into_iter().flat_map(|r| [r, 0, 0, 255]).collect();
            tint_coverage(&Image::rgba8(3, 3, pixels), 0.5, 0.5)
        };
        // 18/255 and 108/255 select colour IDs 2 and 4 via ceil(7 * red).
        let straight = coverage([18, 108, 108, 18, 108, 108, 18, 108, 108]);
        assert_eq!(straight, [0., 0., 0., 1., 0., 0., 0., 0.]);
        let corner = coverage([18, 18, 18, 18, 108, 108, 18, 108, 108]);
        assert_eq!(corner, [0., 9. / 32., 0., 23. / 32., 0., 0., 0., 0.]);
    }

    #[test]
    fn glove_pattern_uses_the_authored_scale_center_rotation_and_offset() {
        let transform = Transform::read(
            &Params::from([
                (
                    "g_vPatternTexCoordCenter".into(),
                    Value::Numbers(vec![0.25, 0.5]),
                ),
                (
                    "g_vPatternTexCoordScale".into(),
                    Value::Numbers(vec![2., 3.]),
                ),
                (
                    "g_vPatternTexCoordOffset".into(),
                    Value::Numbers(vec![0.1, -0.3]),
                ),
                (
                    "g_fPatternTexCoordRotation".into(),
                    Value::Numbers(vec![90.]),
                ),
            ]),
            "Pattern",
        );
        let [u, v] = transform.uv(0.5, 0.75);
        assert!((u + 0.4).abs() < 1e-6 && (v - 0.7).abs() < 1e-6);
    }
}
