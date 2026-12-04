//! A model's chosen meshes as one [`format::MODEL`](super::format::MODEL)
//! artifact: joints remapped to the model's own bones, authored normals, and
//! the colour textures of the materials.
use std::collections::HashMap;

use serde::Serialize;

use super::{
    Source,
    format::{
        Alpha, Attachment, DistanceContrast, Draw, Eyes, Indices, Label, MAX_SHORT_VERTICES, MODEL,
        Material, Metal, ModelMip, ModelRole, ModelTexture, Opacity, SkinScattering, SkinnedModel,
    },
    kit::write_skeleton,
    skins::{PaintBake, SurfaceParams, character_surface, weapon_surface},
    stickers::{self, Sticker},
};
use crate::{
    AlphaMode, Kv3Value, Result, SourceAssetError, VtexMip,
    container::{Encoding, Section},
    decode_vtex_mask_chain, decode_vtex_mip_chain,
    map_render::{
        model::{Mesh, Model},
        normals,
        pose::{Bone, Motion, world},
    },
    material::{self, ResolvedMaterial},
    resource::Resource,
    vtex::{TextureUse, decode_model_rg, decode_vtex_linear_chain},
};

/// A model ready to encode.
#[derive(Debug, Default)]
pub(super) struct Assembled {
    pub(super) role: ModelRole,
    pub(super) model_path: String,
    pub(super) rig: Option<String>,
    pub(super) attachments: Vec<Attachment>,
    pub(super) bones: Vec<Bone>,
    /// Per bone, row major.
    pub(super) inverse_binds: Vec<[[f32; 4]; 3]>,
    pub(super) positions: Vec<[f32; 3]>,
    pub(super) normals: Vec<Option<[f32; 3]>>,
    pub(super) uvs: Vec<[f32; 2]>,
    pub(super) joints: Vec<[u8; 4]>,
    pub(super) weights: Vec<[u8; 4]>,
    pub(super) triangles: Vec<[u32; 3]>,
    pub(super) draws: Vec<Draw>,
    pub(super) materials: Vec<Material>,
    pub(super) textures: Vec<(Encoding, Vec<VtexMip>)>,
    /// A sticker layer's corresponding unmarked paint or surface texture.
    pub(super) texture_bases: HashMap<usize, usize>,
    pub(super) attach: Option<[f32; 16]>,
    pub(super) sticker_finish_masks: Vec<StickerFinishMask>,
}

/// Optional VSKM v5 descriptor slots for view-dependent sticker layers.
#[derive(Debug, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StickerFinishMask {
    pub(super) material: usize,
    pub(super) texture: usize,
}

#[derive(Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModelManifest {
    #[serde(flatten)]
    pub(super) model: SkinnedModel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) sticker_finish_masks: Vec<StickerFinishMask>,
}

/// Column major 4x4 of three rows.
pub(super) fn column_major(rows: [[f32; 4]; 3]) -> [f32; 16] {
    std::array::from_fn(|at| {
        let (column, row) = (at / 4, at % 4);
        if row == 3 {
            if column == 3 { 1.0 } else { 0.0 }
        } else {
            rows[row][column]
        }
    })
}

/// Normals smoothed over vertices that lie at the same place, whatever draw
/// or seam split them.
fn smooth_normals(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut places = HashMap::new();
    let mut welded = Vec::new();
    let place = positions
        .iter()
        .map(|position| {
            *places.entry(position.map(f32::to_bits)).or_insert_with(|| {
                welded.push(*position);
                u32::try_from(welded.len() - 1).expect("fewer places than vertices")
            })
        })
        .collect::<Vec<_>>();
    let triangles = triangles
        .iter()
        .map(|triangle| triangle.map(|index| place[index as usize]))
        .collect::<Vec<_>>();
    let smooth = normals(&welded, &triangles);
    place.iter().map(|&at| smooth[at as usize]).collect()
}

/// Encode a model.
pub(super) fn encode(model: Assembled) -> Result<Vec<u8>> {
    let vertices = model.positions.len();
    let mut section = Section::new(
        MODEL,
        vertices * 44 + model.triangles.len() * 12 + (4 << 20),
        MODEL.limit,
    );
    let names = model
        .bones
        .iter()
        .map(|bone| bone.name.clone())
        .collect::<Vec<_>>();
    let parents = model
        .bones
        .iter()
        .map(|bone| bone.parent)
        .collect::<Vec<_>>();
    let bind = model.bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let skeleton = write_skeleton(&mut section, &names, &parents, &bind)?;
    let inverse_binds = section.floats(
        model
            .inverse_binds
            .iter()
            .flat_map(|rows| column_major(*rows)),
    )?;
    let fallback = (model.normals.len() != vertices || model.normals.iter().any(Option::is_none))
        .then(|| smooth_normals(&model.positions, &model.triangles));
    let positions = section.floats(model.positions.iter().flatten().copied())?;
    let normals = section.floats((0..vertices).flat_map(|vertex| {
        model
            .normals
            .get(vertex)
            .copied()
            .flatten()
            .unwrap_or_else(|| fallback.as_ref().expect("missing authored normal")[vertex])
    }))?;
    let uvs = section.floats(model.uvs.iter().flatten().copied())?;
    let joints = section.view(model.joints.iter().flatten().copied())?;
    let weights = section.view(model.weights.iter().flatten().copied())?;
    let corners = model.triangles.iter().flatten().copied();
    let (offset, width) = if vertices <= MAX_SHORT_VERTICES {
        let shorts =
            corners.map(|index| u16::try_from(index).expect("fewer vertices than a short names"));
        (section.view(shorts.flat_map(u16::to_le_bytes))?, 2)
    } else {
        (section.view(corners.flat_map(u32::to_le_bytes))?, 4)
    };
    let textures = model
        .textures
        .iter()
        .enumerate()
        .map(|(index, (encoding, mips))| {
            // Keep large CPU bakes lossless while leaving native BC blocks
            // and the small VSKM textures directly uploadable.
            let compress = *encoding == Encoding::Rgba8 && model.attach.is_some();
            let base = model
                .texture_bases
                .get(&index)
                .copied()
                .filter(|&base| base < index && model.textures[base].0 == *encoding);
            let mips = mips
                .iter()
                .enumerate()
                .map(|(level, mip)| {
                    let length = mip.data.len();
                    let base_mip = base
                        .and_then(|index| model.textures[index].1.get(level))
                        .filter(|base| (base.width, base.height) == (mip.width, mip.height));
                    let (packed, xor_texture) = pack_level(mip, compress, base.zip(base_mip));
                    Ok(ModelMip {
                        width: mip.width,
                        height: mip.height,
                        offset: section
                            .view(packed.as_deref().unwrap_or(&mip.data).iter().copied())?,
                        length,
                        lz4_length: packed.as_ref().map(Vec::len),
                        xor_texture,
                    })
                })
                .collect::<Result<_>>()?;
            Ok(ModelTexture {
                encoding: *encoding,
                mips,
            })
        })
        .collect::<Result<_>>()?;
    let manifest = SkinnedModel {
        role: model.role,
        model_path: model.model_path,
        rig: model.rig,
        attachments: model.attachments,
        skeleton,
        inverse_binds,
        vertex_count: vertices,
        positions,
        normals,
        uvs,
        joints,
        weights,
        indices: Indices {
            offset,
            count: model.triangles.len() * 3,
            width,
        },
        draws: model.draws,
        materials: model.materials,
        textures,
        attach: model.attach,
    };
    MODEL.seal(
        &ModelManifest {
            model: manifest,
            sticker_finish_masks: model.sticker_finish_masks,
        },
        section.bytes,
        MODEL.limit,
    )
}

fn pack_level(
    mip: &VtexMip,
    compress: bool,
    base: Option<(usize, &VtexMip)>,
) -> (Option<Vec<u8>>, Option<usize>) {
    if !compress || mip.data.len() < 64 * 1024 {
        return (None, None);
    }
    if let Some((index, base)) = base {
        let delta = mip
            .data
            .iter()
            .zip(&base.data)
            .map(|(a, b)| a ^ b)
            .collect::<Vec<_>>();
        let bytes = lz4_flex::block::compress(&delta);
        if bytes.len() < mip.data.len() {
            return (Some(bytes), Some(index));
        }
    }
    let bytes = lz4_flex::block::compress(&mip.data);
    ((bytes.len() < mip.data.len()).then_some(bytes), None)
}

/// The levels of a bake as an RGBA texture.
pub(super) fn baked_levels(bake: PaintBake) -> Vec<VtexMip> {
    bake.mips
        .into_iter()
        .zip(0..)
        .map(|(data, level)| {
            let edge = (bake.edge >> level).max(1);
            VtexMip {
                width: edge,
                height: edge,
                data,
            }
        })
        .collect()
}

/// How a draw's material is drawn: its own colour texture at `edge` or a bake
/// in its place.
pub(super) trait Colour {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>>;

    fn stickers(&self, _material: &str) -> &[Sticker] {
        &[]
    }
}

/// The chosen meshes of a model, each joint on its own model bone or, with
/// `rigid`, every vertex on bone 0.
pub(super) fn assemble(
    source: &Source,
    model: &Model,
    meshes: &[&Mesh],
    rigid: bool,
    edge: u32,
    colour: &impl Colour,
) -> Result<Assembled> {
    assemble_parts(source, model, &[(model, meshes, edge)], rigid, colour)
}

pub(super) fn assemble_parts(
    source: &Source,
    model: &Model,
    parts: &[(&Model, &[&Mesh], u32)],
    rigid: bool,
    colour: &impl Colour,
) -> Result<Assembled> {
    let bones = model.skeleton.clone();
    if bones.is_empty() {
        return Err(MODEL.invalid("model without a skeleton"));
    }
    let bind = bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let bind_world = world(bones.iter().map(|bone| bone.parent), &bind);
    let mut inverse_binds = bind_world
        .iter()
        .map(|motion| motion.inverse().rows())
        .collect::<Vec<_>>();
    let mut assembled = Assembled {
        bones,
        ..Assembled::default()
    };
    let mut materials = HashMap::new();
    let mut textures = HashMap::new();
    for (part, mesh, edge) in parts
        .iter()
        .flat_map(|&(part, meshes, edge)| meshes.iter().map(move |&mesh| (part, mesh, edge)))
    {
        let joint_model = |bone: usize| {
            if std::ptr::eq(part, model) {
                return Ok(bone);
            }
            let name = &part.skeleton[bone].name;
            assembled
                .bones
                .iter()
                .position(|bone| bone.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| MODEL.invalid(format!("attachment joint {name} missing from agent")))
        };
        let joint = |joint: u8| -> Result<u8> {
            let bone = mesh.bones.get(usize::from(joint)).ok_or_else(|| {
                MODEL.invalid(format!("joint {joint} outside mesh {}", mesh.name))
            })?;
            u8::try_from(joint_model(bone.model)?)
                .map_err(|_| MODEL.invalid("more bones than a byte names"))
        };
        if !rigid {
            for bone in &mesh.bones {
                let slot = inverse_binds
                    .get_mut(joint_model(bone.model)?)
                    .ok_or_else(|| MODEL.invalid("joint outside the model's skeleton"))?;
                *slot = bone.inverse_bind;
            }
        }
        for draw in &mesh.draws {
            if draw.triangles.is_empty() {
                continue;
            }
            let base = u32::try_from(assembled.positions.len())
                .map_err(|_| MODEL.invalid("vertex count"))?;
            assembled.positions.extend(&draw.positions);
            assembled
                .normals
                .extend((0..draw.positions.len()).map(|vertex| draw.normals.get(vertex).copied()));
            let mut uv_transform = None;
            for vertex in 0..draw.positions.len() {
                let (joints, weights) = if rigid {
                    ([0; 4], [255, 0, 0, 0])
                } else {
                    let first = match draw.joints.get(vertex) {
                        Some(&joints) => joints,
                        None => [0; 4],
                    };
                    match draw.weights.get(vertex) {
                        Some(&weights) => {
                            let mut joints = [0; 4];
                            for ((slot, &own), &weight) in
                                joints.iter_mut().zip(&first).zip(&weights)
                            {
                                *slot = if weight == 0 { 0 } else { joint(own)? };
                            }
                            (joints, weights)
                        }
                        None if mesh.bones.is_empty() && draw.joints.is_empty() => {
                            ([0; 4], [255, 0, 0, 0])
                        }
                        None => ([joint(first[0])?; 4], [255, 0, 0, 0]),
                    }
                };
                assembled.joints.push(joints);
                assembled.weights.push(weights);
            }
            let decals = colour.stickers(&draw.material);
            let decorated;
            let undecorated;
            let variants: [(&[[u32; 3]], &[Sticker]); 2] =
                if decals.is_empty() || draw.second_uvs.is_empty() {
                    [(&draw.triangles, &[]), (&[], &[])]
                } else {
                    // UV0 can be reused by charts with no sticker coverage in UV2.
                    // Keep those faces on the undecorated material.
                    (decorated, undecorated) = draw
                        .triangles
                        .iter()
                        .copied()
                        .partition::<Vec<_>, _>(|triangle| {
                            stickers::overlaps_sticker(
                                stickers::sticker_uvs(&draw.second_uvs, *triangle),
                                decals,
                            )
                        });
                    [(&decorated, decals), (&undecorated, &[])]
                };
            let mut resolved = [None; 2];
            let mut shared_paint = None;
            // Materialize the unmarked textures before the sticker variant.
            // The draws below keep the model's original triangle order.
            for (variant, (triangles, decals)) in variants.into_iter().enumerate().rev() {
                if triangles.is_empty() {
                    continue;
                }
                let material_key = (
                    draw.material.as_str(),
                    edge,
                    !decals.is_empty(),
                    draw.tint.map(f32::to_bits),
                );
                let (material, uv) = if let Some(&cached) = materials.get(&material_key) {
                    cached
                } else {
                    let index = assembled.materials.len();
                    let paint = if let Some(paint) = shared_paint.take() {
                        paint
                    } else {
                        let paint = colour.bake(&draw.material)?;
                        if variant == 1 {
                            shared_paint = Some(paint.clone());
                        }
                        paint
                    };
                    let (resolved, finish_mask, uv) = material_of(
                        source,
                        &draw.material,
                        draw.tint,
                        edge,
                        paint,
                        decals,
                        &mut textures,
                        &mut assembled.textures,
                    )?;
                    assembled.materials.push(resolved);
                    if let Some(texture) = finish_mask {
                        assembled.sticker_finish_masks.push(StickerFinishMask {
                            material: index,
                            texture,
                        });
                    }
                    materials.insert(material_key, (index, uv));
                    (index, uv)
                };
                resolved[variant] = Some((material, uv));
            }
            if let [Some((marked, _)), Some((base, _))] = resolved {
                let marked = assembled.materials[marked];
                let base = assembled.materials[base];
                for (marked, base) in [
                    (marked.texture, base.texture),
                    (marked.surface.normal, base.surface.normal),
                    (
                        marked.surface.roughness_metalness,
                        base.surface.roughness_metalness,
                    ),
                ] {
                    if let Some((marked, base)) = marked.zip(base) {
                        assembled.texture_bases.insert(marked, base);
                    }
                }
            }
            for ((triangles, _), material) in variants.into_iter().zip(resolved) {
                let Some((material, uv)) = material else {
                    continue;
                };
                uv_transform = Some(uv);
                let first = assembled.triangles.len() * 3;
                assembled.triangles.extend(
                    triangles
                        .iter()
                        .map(|triangle| triangle.map(|index| index + base)),
                );
                let count = triangles.len() * 3;
                match assembled.draws.last_mut() {
                    Some(last) if last.material == material && last.first + last.count == first => {
                        last.count += count;
                    }
                    _ => assembled.draws.push(Draw {
                        first,
                        count,
                        material,
                    }),
                }
            }
            let (scale, offset) = uv_transform.expect("a nonempty draw has a material");
            assembled.uvs.extend(
                draw.uvs
                    .iter()
                    .map(|uv| std::array::from_fn(|axis| uv[axis] * scale[axis] + offset[axis])),
            );
        }
    }
    if assembled.triangles.is_empty() {
        return Err(MODEL.invalid("nothing to draw"));
    }
    assembled.inverse_binds = inverse_binds;
    Ok(assembled)
}

/// The alpha test reference of materials that do not set one.
const HALF: f32 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TextureRole {
    Colour,
    Normal,
    Occlusion,
}

impl TextureRole {
    fn read(self, bytes: &[u8], edge: u32) -> Result<(Encoding, Vec<VtexMip>)> {
        let chain = match self {
            Self::Colour => decode_vtex_mip_chain(bytes, edge)?,
            Self::Normal => decode_model_rg(bytes, edge, TextureUse::NormalRoughness)?,
            Self::Occlusion => match decode_vtex_linear_chain(bytes, edge) {
                Err(SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                    return Ok((Encoding::R8, decode_vtex_mask_chain(bytes, edge)?));
                }
                other => other?,
            },
        };
        Ok((Encoding::of_vtex(chain.encoding), chain.mips))
    }
}

/// A draw's material and the texture it names, read once per name.
type UvTransform = ([f32; 2], [f32; 2]);

/// The scope surfaces use two scalar expressions over the same render
/// attribute. The bytecode operands are little-endian float literals.
fn ironsight_opacity(data: &Kv3Value) -> Result<Option<Opacity>> {
    let Some(attributes) = data.get("m_renderAttributesUsed") else {
        return Ok(None);
    };
    if !attributes.array()?.iter().any(|attribute| {
        attribute
            .string()
            .is_ok_and(|name| name == "$ent_ironsight")
    }) {
        return Ok(None);
    }
    let Some(params) = data.get("m_dynamicParams") else {
        return Ok(None);
    };
    for param in params.array()? {
        if param.field("m_name")?.string()? != "g_flOpacityScale" {
            continue;
        }
        // PUSH(1), RENDER_ATTRIBUTE($ent_ironsight), SUB, PUSH(x), operation, END.
        // The attribute token is Source 2's hash of "$ent_ironsight".
        let [
            0x07,
            0,
            0,
            0x80,
            0x3f,
            0x19,
            0xce,
            0xd8,
            0x59,
            0xe2,
            0x14,
            0x07,
            a,
            b,
            c,
            d,
            tail @ ..,
        ] = param.field("m_value")?.blob()?
        else {
            return Err(MODEL.invalid("unsupported ironsight opacity expression"));
        };
        let value = f32::from_le_bytes([*a, *b, *c, *d]);
        return match tail {
            [0x06, 0x15, 0, 0] => Ok(Some(Opacity::IronsightPower { exponent: value })),
            [0x15, 0] => Ok(Some(Opacity::IronsightScale { scale: value })),
            _ => Err(MODEL.invalid("unsupported ironsight opacity operation")),
        };
    }
    Ok(None)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one material bake shares the caller's texture index and output"
)]
#[expect(
    clippy::float_cmp,
    reason = "only exact full opacity needs no opacity override"
)]
fn material_of(
    source: &Source,
    name: &str,
    instance_tint: [f32; 4],
    edge: u32,
    mut bake: Option<PaintBake>,
    decals: &[Sticker],
    indices: &mut HashMap<(String, TextureRole, u32), usize>,
    textures: &mut Vec<(Encoding, Vec<VtexMip>)>,
) -> Result<(Material, Option<usize>, UvTransform)> {
    let data = crate::decode_kv3(
        Resource::parse(&source.read(name)?)?
            .required(*b"DATA")?
            .data,
    )?;
    let surface = match material::resolve(name, Some(&data))? {
        ResolvedMaterial::Surface(surface) => surface,
        ResolvedMaterial::Skip(reason) => {
            return Err(MODEL.invalid(format!("{name} cannot be drawn: {reason:?}")));
        }
    };
    let (alpha, alpha_cutoff) = match surface.alpha {
        AlphaMode::Opaque => (Alpha::Opaque, HALF),
        AlphaMode::Cutout { reference } => (Alpha::Test, reference.clamp(0.0, 1.0)),
        AlphaMode::Blend | AlphaMode::Additive | AlphaMode::Multiply | AlphaMode::Mod2x => {
            (Alpha::Blend, HALF)
        }
    };
    let uv = (surface.uv_scale, surface.uv_offset);
    let tint = material::model_tint(&data)?;
    let params = SurfaceParams::read(&data)?;
    let sheen =
        (surface.shader == "csgo_character" && params.enabled("F_CLOTH_SHADING")).then(|| {
            let [r, g, b] = params
                .vector("g_flSheenTintColor", [1.0; 3])
                .map(material::srgb_to_linear);
            [r, g, b, params.vector("g_flSheenScale", [0.667])[0]]
        });
    let opacity = if alpha == Alpha::Blend {
        ironsight_opacity(&data)?.or_else(|| {
            let value = surface.opacity * instance_tint[3];
            (value != 1.0).then_some(Opacity::Constant { value })
        })
    } else {
        None
    };
    let distance_contrast =
        if surface.shader == "csgo_character" && params.enabled("F_DISTANCE_CONTRAST_ADJUSTMENT") {
            let average_albedo = match &surface.color_texture {
                Some(path) => decode_vtex_mip_chain(&source.read(path)?, 4)?.reflectivity,
                None => [1.0; 3],
            };
            Some(DistanceContrast {
                exposure: params.vector("g_fDistanceContrastExposure", [0.6])[0],
                average_albedo,
            })
        } else {
            None
        };
    let material = Material {
        texture: None,
        surface: super::format::SurfaceMaps::default(),
        tint: std::array::from_fn(|axis| {
            let linear = material::srgb_to_linear(instance_tint[axis]);
            tint[axis] * (1.0 + (linear - 1.0) * surface.model_tint_amount)
        }),
        sheen,
        eyes: None,
        distance_contrast,
        opacity,
        unlit: params.enabled("F_UNLIT") || surface.shader == "csgo_unlitgeneric",
        alpha,
        alpha_cutoff,
        additive: surface.alpha == AlphaMode::Additive,
        two_sided: surface.two_sided,
        metal: Metal::None,
        label: match name {
            "weapons/models/shared/stattrak/materials/stattrak_module_display.vmat" => {
                Some(Label::StatTrak)
            }
            "weapons/models/shared/stattrak/materials/stattrak_module_display_knife.vmat" => {
                Some(Label::StatTrakKnife)
            }
            "weapons/models/shared/nametag/materials/nametag_default.vmat" => Some(Label::NameTag),
            _ => None,
        },
    };
    let decals = if surface.shader == "csgo_weapon" && alpha == Alpha::Opaque {
        decals
    } else {
        &[]
    };
    let edge = if bake.is_none() && decals.is_empty() {
        edge.min(super::VIEWMODEL_EDGE)
    } else {
        edge
    };
    let paint_edge = bake.as_ref().map_or(edge, |paint| paint.edge);
    if !decals.is_empty() {
        let layer = surface.surface_layers.first();
        let (packed, mut metalness_range, metalness_transition_bias) =
            material::weapon_roughness_metalness(&data)?;
        let paint = bake.as_mut().and_then(|paint| paint.surface.take());
        if paint.is_some() {
            metalness_range = [0.0, 1.0];
        }
        let packed = weapon_surface(
            source.package,
            packed,
            layer.and_then(|layer| layer.occlusion.as_deref()),
            paint,
            paint_edge,
        )?;
        let decals = stickers::bake(
            source,
            name,
            surface.color_texture.as_deref(),
            layer.and_then(|layer| layer.normal_roughness.as_deref()),
            bake,
            packed,
            metalness_range,
            decals,
            edge,
        )?;
        let index = textures.len();
        textures.extend(
            [decals.colour, decals.normal, decals.surface]
                .map(|bake| (Encoding::Rgba8, baked_levels(bake))),
        );
        let finish_mask = (!decals.finishes.is_empty()).then(|| {
            let index = textures.len();
            textures.extend(
                decals
                    .finishes
                    .into_iter()
                    .map(|levels| (Encoding::Rgba8, levels)),
            );
            index
        });
        return Ok((
            Material {
                texture: Some(index),
                surface: super::format::SurfaceMaps {
                    normal: Some(index + 1),
                    roughness_metalness: Some(index + 2),
                    occlusion: Some(index + 2),
                    metalness_range: [0.0, 1.0],
                    metalness_transition_bias,
                    ..Default::default()
                },
                ..material
            },
            finish_mask,
            uv,
        ));
    }
    let (baked_colour, painted_surface, painted_normal) = if let Some(mut bake) = bake {
        let surface = bake.surface.take();
        let normal = bake.normal.take().map(|normal| {
            let index = textures.len();
            textures.push((
                Encoding::Rgba8,
                baked_levels(super::skins::surface_mips(edge, normal)),
            ));
            index
        });
        let index = textures.len();
        textures.push((Encoding::Rgba8, baked_levels(bake)));
        (Some(index), surface, normal)
    } else {
        (None, None, None)
    };
    let texture = |name: Option<&str>,
                   role: TextureRole,
                   indices: &mut HashMap<_, _>,
                   textures: &mut Vec<_>|
     -> Result<Option<usize>> {
        name.map(|name| {
            let entry = indices.entry((name.to_owned(), role, edge));
            Ok(match entry {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let index = textures.len();
                    textures.push(role.read(&source.read(name)?, edge)?);
                    entry.insert(index);
                    index
                }
            })
        })
        .transpose()
    };
    let colour_index = if baked_colour.is_some() {
        baked_colour
    } else {
        texture(
            surface.color_texture.as_deref(),
            TextureRole::Colour,
            indices,
            textures,
        )?
    };
    let layer = surface.surface_layers.first();
    let eyes = if params.enabled("F_EYEBALLS") || surface.shader == "csgo_eyeball" {
        let albedo = texture(
            params.texture("g_tEyeAlbedo1"),
            TextureRole::Colour,
            indices,
            textures,
        )?;
        let mask = texture(
            params.texture("g_tEyeMask1"),
            TextureRole::Occlusion,
            indices,
            textures,
        )?;
        albedo.zip(mask).map(|(albedo, mask)| Eyes {
            albedo,
            mask,
            radius: params.vector("g_flEyeBallRadius1", [0.6])[0],
            iris_size: params.vector("g_flEyeIrisSize1", [1.0])[0],
            pupil_size: params.vector("g_flEyePupilSize1", [0.15])[0],
            hue_shift: params.vector("g_flEyeHueShift1", [0.0])[0],
            saturation: params.vector("g_flEyeSaturation1", [1.0])[0],
            walleye: [
                params.vector("g_flEyeBallWalleyeL1", [0.0])[0],
                -params.vector("g_flEyeBallWalleyeR1", [0.0])[0],
            ],
            point_at_target: params.vector("g_bPointAtEyeTarget1", [1.0])[0] != 0.0,
        })
    } else {
        None
    };
    let normal_path = layer.and_then(|layer| layer.normal_roughness.as_deref());
    let ao_path = layer.and_then(|layer| layer.occlusion.as_deref());
    let mut metal = if baked_colour.is_some() {
        Metal::Alpha
    } else {
        Metal::None
    };
    let mut maps = if surface.shader == "csgo_weapon" {
        let (packed, metalness_range, metalness_transition_bias) =
            material::weapon_roughness_metalness(&data)?;
        let normal = texture(normal_path, TextureRole::Normal, indices, textures)?;
        let painted = painted_surface.is_some();
        let packed = weapon_surface(source.package, packed, ao_path, painted_surface, paint_edge)?
            .map(|bake| {
                let index = textures.len();
                textures.push((Encoding::Rgba8, baked_levels(bake)));
                index
            });
        metal = Metal::None;
        super::format::SurfaceMaps {
            normal,
            normal_roughness_in_blue: false,
            roughness_metalness: packed,
            occlusion: packed,
            metalness_range: if painted { [0.0, 1.0] } else { metalness_range },
            metalness_transition_bias,
            ..Default::default()
        }
    } else if surface.shader == "csgo_character" {
        let normal = match painted_normal {
            Some(index) => Some(index),
            None => texture(normal_path, TextureRole::Normal, indices, textures)?,
        };
        let packed = if let Some(surface) = painted_surface {
            super::skins::surface_mips(edge, surface)
        } else {
            let colour = baked_colour.map(|index| textures[index].1[0].data.as_slice());
            character_surface(source.package, &data, normal_path, ao_path, colour, edge)?
        };
        let index = textures.len();
        textures.push((Encoding::Rgba8, baked_levels(packed)));
        super::format::SurfaceMaps {
            normal,
            roughness_metalness: Some(index),
            occlusion: Some(index),
            metalness_range: [0.0, 1.0],
            ..Default::default()
        }
    } else if surface.shader == "csgo_simple_liquid" {
        // The glass keeps its own shader layout: colour A is metalness and the
        // same sample provides its normal (RG) and surface roughness (B).
        let normal = texture(
            material::glass_normal_roughness(&data)?,
            TextureRole::Normal,
            indices,
            textures,
        )?;
        metal = Metal::Alpha;
        super::format::SurfaceMaps {
            normal,
            normal_roughness_in_blue: normal.is_some(),
            ..Default::default()
        }
    } else {
        let normal = texture(normal_path, TextureRole::Normal, indices, textures)?;
        let occlusion = texture(ao_path, TextureRole::Occlusion, indices, textures)?;
        super::format::SurfaceMaps {
            normal,
            occlusion,
            normal_roughness_in_blue: normal
                .is_some_and(|index| textures[index].0 != Encoding::Bc5),
            ..Default::default()
        }
    };
    if matches!(surface.shader.as_str(), "csgo_character" | "csgo_weapon") {
        if params.enabled("F_ANISOTROPIC_GLOSS") {
            maps.anisotropic_gloss = texture(
                params.texture("g_tAnisoGloss"),
                // HemiOctAnisoRoughness is a compiler step on the native gloss image.
                TextureRole::Normal,
                indices,
                textures,
            )?;
            if maps.anisotropic_gloss.is_some()
                && params.enabled("F_SPHERICAL_PROJECTED_ANISOTROPIC_TANGENTS")
            {
                let [x, y, z] = params.vector("g_vSphericalAnisotropyPole", [0.0, 0.0, 1.0]);
                maps.spherical_anisotropy = Some([
                    x,
                    y,
                    z,
                    params.vector("g_vSphericalAnisotropyAngle", [0.0])[0],
                ]);
            }
        }
        if params.enabled("F_SUBSURFACE_SCATTERING")
            && let (Some(mask), Some(falloff)) = (
                params.texture("g_tSssMask"),
                params.texture("g_tDiffuseFalloff"),
            )
        {
            let mask = texture(Some(mask), TextureRole::Occlusion, indices, textures)?.unwrap();
            let diffuse_falloff =
                texture(Some(falloff), TextureRole::Colour, indices, textures)?.unwrap();
            maps.skin_scattering = Some(SkinScattering {
                mask,
                diffuse_falloff,
                curvature_scale: params.vector("g_flCurvatureScale", [1.0])[0],
                normal_softness: params.vector("g_vNormalSoftness", [0.0; 3]),
            });
        }
    }
    Ok((
        Material {
            texture: colour_index,
            surface: maps,
            metal,
            eyes,
            ..material
        },
        None,
        uv,
    ))
}

/// The inverse of a bone's bind world, column major.
pub(super) fn inverse_bind_world(bones: &[Bone], bone: usize) -> [f32; 16] {
    let bind = bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let placed: Motion = world(bones.iter().map(|bone| bone.parent), &bind)[bone];
    column_major(placed.inverse().rows())
}
