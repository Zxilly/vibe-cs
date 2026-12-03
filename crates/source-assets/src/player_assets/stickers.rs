//! CPU decal bake using the weapon's `StickerMarkup` UV regions and installed
//! sticker materials. The game applies view-dependent holographic effects in
//! its shader. This bake retains the material's colour and alpha.
use crate::{Kv3Value, Resource, Result, decode_kv3, map_render::model::Mesh, material, vtex};

use super::{
    Source,
    skins::{
        PaintBake,
        texture::{Image, linear_to_srgb, srgb_to_linear},
    },
};

pub(super) struct Sticker {
    image: vtex::VtexLevel,
    offset: [f32; 2],
    scale: f32,
    angle: (f32, f32),
    wear: f32,
    region: Vec<[[f32; 2]; 3]>,
}

// VMDL stores its authoring metadata as text KV3 inside binary DATA. Read
// only the sticker fields, with quoted text kept outside the delimiter counts.
fn block(input: &str, open: char, close: char) -> Option<(&str, &str)> {
    let start = input.find(open)?;
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, char) in input.char_indices().skip_while(|(index, _)| *index < start) {
        if escaped {
            escaped = false;
        } else if char == '\\' && quoted {
            escaped = true;
        } else if char == '"' {
            quoted = !quoted;
        } else if !quoted && char == open {
            depth += 1;
        } else if !quoted && char == close {
            depth -= 1;
            if depth == 0 {
                return Some((&input[start + 1..index], &input[index + 1..]));
            }
        }
    }
    None
}

fn value<'a>(markup: &'a str, key: &str) -> Option<&'a str> {
    markup.match_indices(key).find_map(|(index, _)| {
        if index > 0 && !markup.as_bytes()[index - 1].is_ascii_whitespace() {
            return None;
        }
        markup[index + key.len()..]
            .trim_start()
            .strip_prefix('=')
            .map(str::trim_start)
    })
}

fn scalar<T: std::str::FromStr>(input: &str) -> Option<T> {
    input
        .split_ascii_whitespace()
        .next()?
        .trim_end_matches(',')
        .parse()
        .ok()
}

fn numbers(input: &str) -> impl Iterator<Item = f32> + '_ {
    input
        .split(|char: char| char == ',' || char.is_ascii_whitespace())
        .filter_map(|number| number.parse::<f32>().ok().filter(|value| value.is_finite()))
}

struct Layout<'a> {
    slot: usize,
    mesh: &'a str,
    offset: [f32; 2],
    scale: f32,
    rotation: f32,
    region: Vec<[[f32; 2]; 3]>,
}

fn layout(markup: &str) -> Option<Layout<'_>> {
    let mut offset = numbers(block(value(markup, "Offset")?, '[', ']')?.0);
    let scale = scalar::<f32>(value(markup, "Scale")?)?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let mut region = Vec::new();
    if let Some((mut polygons, _)) =
        value(markup, "Polygons").and_then(|text| block(text, '[', ']'))
    {
        while let Some((polygon, rest)) = block(polygons, '{', '}') {
            polygons = rest;
            if let Some((vertices, _)) =
                value(polygon, "Vertices").and_then(|text| block(text, '[', ']'))
            {
                let points = numbers(vertices).collect::<Vec<_>>();
                for &[a, b, c, d, e, f] in points.as_chunks::<6>().0 {
                    region.push([[a, b], [c, d], [e, f]]);
                }
            }
        }
    }
    Some(Layout {
        slot: scalar(value(markup, "Index")?)?,
        mesh: value(markup, "Mesh")?.strip_prefix('"')?.split_once('"')?.0,
        offset: [offset.next()?, offset.next()?],
        scale,
        rotation: value(markup, "Rotation")
            .and_then(scalar::<f32>)
            .filter(|value| value.is_finite())
            .unwrap_or_default(),
        region,
    })
}

fn stickermarkup(data: &Kv3Value) -> Vec<Layout<'_>> {
    let Some((mut body, _)) = data
        .get("m_modelInfo")
        .and_then(|info| info.get("m_keyValueText"))
        .and_then(|value| value.string().ok())
        .and_then(|text| value(text, "StickerMarkup"))
        .and_then(|text| block(text, '[', ']'))
    else {
        return Vec::new();
    };
    let mut layouts = Vec::new();
    while let Some((entry, rest)) = block(body, '{', '}') {
        layouts.extend(layout(entry));
        body = rest;
    }
    layouts
}

fn texture_name<'a>(value: &'a Kv3Value, parameter: &str) -> Option<&'a str> {
    value
        .get("m_textureParams")?
        .array()
        .ok()?
        .iter()
        .find_map(|value| {
            if value.get("m_name")?.string().ok()? != parameter {
                return None;
            }
            value.get("m_pValue")?.string().ok()
        })
}

impl Sticker {
    pub(super) fn read(
        source: &Source<'_>,
        model_bytes: &[u8],
        visible_meshes: &[&Mesh],
        slots: [Option<[u32; 7]>; 5],
        edge: u32,
    ) -> Result<Vec<Self>> {
        if slots.iter().all(Option::is_none) {
            return Ok(Vec::new());
        }
        let data = decode_kv3(Resource::parse(model_bytes)?.required(*b"DATA")?.data)?;
        let layouts = stickermarkup(&data);
        let active_layouts = layouts
            .iter()
            .filter(|layout| visible_meshes.iter().any(|mesh| mesh.name == layout.mesh));
        let schema = source.schema()?;
        let mut stickers = Vec::new();
        for (slot, spec) in slots.into_iter().enumerate() {
            let Some([id, version, offset_x, offset_y, scale, rotation, wear]) = spec else {
                continue;
            };
            let Some(path) = schema.stickers.get(&id) else {
                continue;
            };
            let Some(layout) = active_layouts
                .clone()
                .find(|layout| layout.slot == slot)
                .or_else(|| {
                    if version >= 4 {
                        active_layouts.clone().next()
                    } else {
                        None
                    }
                })
            else {
                continue;
            };
            let offset = layout.offset;
            let authored_scale = layout.scale;
            let authored_rotation = layout.rotation;
            let dynamic = [f32::from_bits(offset_x), f32::from_bits(offset_y)];
            let offset = if version >= 4
                && (offset_x != 0 || offset_y != 0)
                && dynamic.iter().all(|value| (-0.65..=0.65).contains(value))
            {
                dynamic
            } else {
                offset
            };
            let scale = f32::from_bits(scale);
            let scale = authored_scale
                * if (0.25..=4.0).contains(&scale) {
                    scale.recip()
                } else {
                    1.0
                };
            let rotation = f32::from_bits(rotation);
            let angle = (authored_rotation
                + if rotation.is_finite() {
                    rotation.rem_euclid(360.0)
                } else {
                    0.0
                })
            .to_radians()
            .sin_cos();
            let wear = f32::from_bits(wear);
            let wear = if wear.is_finite() {
                wear.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let image = match source
                .read(&format!("stickers/{path}.vmat"))
                .and_then(|bytes| decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data))
                .and_then(|material| {
                    let texture = texture_name(&material, "g_tSticker0")
                        .ok_or_else(|| crate::SourceAssetError::EntryNotFound(path.clone()))?;
                    vtex::read_vtex_archive_rgba_level(source.package, texture, edge)
                }) {
                Ok(image) => image,
                Err(error) if error.is_package_fault() => return Err(error),
                Err(_) => continue,
            };
            stickers.push(Self {
                image,
                offset,
                scale,
                angle,
                wear,
                region: layout.region.clone(),
            });
        }
        Ok(stickers)
    }

    fn covers(&self, position: [f32; 2]) -> bool {
        self.region.is_empty()
            || self.region.iter().any(|triangle| {
                let edge = |a: [f32; 2], b: [f32; 2]| {
                    (b[0] - a[0]) * (position[1] - a[1]) - (b[1] - a[1]) * (position[0] - a[0])
                };
                let [a, b, c] = *triangle;
                let edges = [edge(a, b), edge(b, c), edge(c, a)];
                edges.iter().all(|value| *value >= -1e-7)
                    || edges.iter().all(|value| *value <= 1e-7)
            })
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn layer(&self, output: &mut [u8], edge: u32) {
        let (sin, cos) = self.angle;
        for (index, pixel) in output.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (index % edge as usize) as f32;
            let y = (index / edge as usize) as f32;
            let position = [(x + 0.5) / edge as f32 - 0.5, (y + 0.5) / edge as f32 - 0.5];
            let shift_x = (position[0] - self.offset[0]) * self.scale;
            let shift_y = (position[1] - self.offset[1]) * self.scale;
            let u = shift_x * cos + shift_y * sin + 0.5;
            let v = -shift_x * sin + shift_y * cos + 0.5;
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) || !self.covers(position) {
                continue;
            }
            let [red, green, blue, alpha] = self.sample(u, v);
            for (channel, decal) in pixel[..3].iter_mut().zip([red, green, blue]) {
                let base = srgb_to_linear(f32::from(*channel) / 255.0);
                *channel = colour_byte(base * (1.0 - alpha) + decal);
            }
        }
    }

    /// Bilinear filtering in linear, premultiplied colour space. Transparent
    /// or scratched texels contribute no colour to the footprint.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let locate = |uv: f32, size: u32| {
            let coordinate = (uv * size as f32 - 0.5).clamp(0.0, (size - 1) as f32);
            let first = coordinate as usize;
            let fraction = coordinate - first as f32;
            [
                (first, 1.0 - fraction),
                ((first + 1).min(size as usize - 1), fraction),
            ]
        };
        let mut filtered = [0.0; 4];
        for (y, wy) in locate(v, self.image.height) {
            for (x, wx) in locate(u, self.image.width) {
                let at = (y * self.image.width as usize + x) * 4;
                let decal = &self.image.data[at..at + 4];
                let scratch = (x.wrapping_mul(73) ^ y.wrapping_mul(151) ^ (x >> 2)) & 255;
                let mask = ((scratch as f32 / 255.0 - self.wear) * 8.0 + 1.0).clamp(0.0, 1.0);
                let weight = wx * wy * f32::from(decal[3]) / 255.0 * mask;
                for channel in 0..3 {
                    filtered[channel] += weight * srgb_to_linear(f32::from(decal[channel]) / 255.0);
                }
                filtered[3] += weight;
            }
        }
        filtered
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped byte"
)]
fn colour_byte(linear: f32) -> u8 {
    (linear_to_srgb(linear.clamp(0.0, 1.0)) * 255.0).round() as u8
}

#[allow(clippy::cast_precision_loss, reason = "bounded texture coordinates")]
pub(super) fn bake(
    source: &Source<'_>,
    material_name: &str,
    painted: Option<PaintBake>,
    stickers: &[Sticker],
    edge: u32,
) -> Result<Option<PaintBake>> {
    let (mut colour, surface_maps) = if let Some(painted) = painted {
        (
            painted
                .mips
                .into_iter()
                .next()
                .expect("paint has a base mip"),
            painted.surface,
        )
    } else {
        let material_data = decode_kv3(
            Resource::parse(&source.read(material_name)?)?
                .required(*b"DATA")?
                .data,
        )?;
        let material::ResolvedMaterial::Surface(surface) =
            material::resolve(material_name, Some(&material_data))?
        else {
            return Ok(None);
        };
        let Some(path) = surface.color_texture else {
            return Ok(None);
        };
        let image = match vtex::read_vtex_archive_rgba_level(source.package, &path, edge) {
            Ok(image) => image,
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => return Ok(None),
        };
        let image = Image::rgba8(image.width, image.height, image.data);
        let mut base = Vec::with_capacity((edge * edge * 4) as usize);
        for y in 0..edge {
            for x in 0..edge {
                let u = (x as f32 + 0.5) / edge as f32;
                let v = (y as f32 + 0.5) / edge as f32;
                let [red, green, blue, _] = image.sample_srgb(u, v, [true; 2]);
                base.extend([colour_byte(red), colour_byte(green), colour_byte(blue), 0]);
            }
        }
        (base, None)
    };
    for sticker in stickers {
        sticker.layer(&mut colour, edge);
    }
    let mut bake = PaintBake::with_mips(edge, colour);
    bake.surface = surface_maps;
    Ok(Some(bake))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL"]
    fn real_ak47_applies_installed_sticker_at_its_authored_layout() {
        let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
        let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
        let args = (420, 572, 0.07);
        let mut slots = [None; 5];
        slots[0] = Some([5342, 0, 0, 0, 0, 0, 0]);
        super::super::with_source(&store, |source| {
            let name = "weapons/models/ak47/weapon_rif_ak47.vmdl";
            let bytes = source.read(name).unwrap();
            let model = super::super::read_model(source, name).unwrap();
            let material = source.read("stickers/antwerp2022/spir_gold.vmat").unwrap();
            let material = decode_kv3(
                Resource::parse(&material)
                    .unwrap()
                    .required(*b"DATA")
                    .unwrap()
                    .data,
            )
            .unwrap();
            let texture =
                texture_name(&material, "g_tSticker0").expect("sticker texture parameter");
            let image = vtex::read_vtex_archive_rgba_level(source.package, texture, 128)
                .expect("sticker mip");
            assert!(
                image
                    .data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[3] > 0)
            );
            assert_eq!(
                source
                    .schema()
                    .unwrap()
                    .stickers
                    .get(&5342)
                    .map(String::as_str),
                Some("antwerp2022/spir_gold")
            );
            let decals = Sticker::read(
                source,
                &bytes,
                &super::super::weapon_body(&model, true),
                slots,
                256,
            )
            .unwrap();
            assert_eq!(decals.len(), 1, "authored sticker layout");
            let mut pixels = vec![0; 256 * 256 * 4];
            decals[0].layer(&mut pixels, 256);
            assert!(
                pixels.iter().any(|&value| value != 0),
                "UV decal changes raster pixels"
            );
            Ok(())
        })
        .unwrap();
        for (first_person, paint) in [
            (false, None),
            (false, Some(args)),
            (true, Some((180, 572, 0.1172))),
        ] {
            let build = |slots| {
                if first_person {
                    store.build_first_person_weapon(7, paint, slots, false, false, None)
                } else {
                    super::super::build_weapon_appearance(
                        &store, 7, paint, slots, false, false, None,
                    )
                }
                .unwrap()
            };
            let plain = build([None; 5]);
            let sticker = build(slots);
            assert_ne!(plain, sticker, "the sticker changes the baked bytes");
            let (base, base_binary) = super::super::parse_model(&plain, true).unwrap();
            let (model, binary) = super::super::parse_model(&sticker, true).unwrap();
            if first_person {
                assert!(
                    model
                        .materials
                        .iter()
                        .filter_map(|material| material.texture)
                        .any(|index| model.textures[index].mips[0].width
                            == super::super::VIEWMODEL_EDGE)
                );
            }
            for (base, surface) in base
                .materials
                .iter()
                .map(|material| material.surface)
                .zip(model.materials.iter().map(|material| material.surface))
            {
                assert!(surface.normal.is_some());
                assert_eq!(surface.roughness_metalness, surface.occlusion);
                assert!(surface.occlusion.is_some());
                assert!(base.roughness_metalness.is_some());
            }
            let slots = |material: &super::super::format::Material| {
                [
                    material.surface.normal,
                    material.surface.roughness_metalness,
                ]
            };
            for (base_slot, slot) in base
                .materials
                .iter()
                .flat_map(slots)
                .zip(model.materials.iter().flat_map(slots))
            {
                let base_mip = &base.textures[base_slot.unwrap()].mips[0];
                let mip = &model.textures[slot.unwrap()].mips[0];
                assert_eq!(
                    &base_binary[base_mip.offset..base_mip.offset + base_mip.length],
                    &binary[mip.offset..mip.offset + mip.length]
                );
            }
            println!(
                "AK gold sticker first_person={first_person}, paint={paint:?}: {} bytes, {}/{} materials with normal and packed PBR",
                sticker.len(),
                model
                    .materials
                    .iter()
                    .filter(|material| material.surface.normal.is_some()
                        && material.surface.occlusion.is_some())
                    .count(),
                model.materials.len()
            );
        }
    }
}
