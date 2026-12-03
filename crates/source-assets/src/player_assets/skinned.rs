//! A model's chosen meshes as one [`format::MODEL`](super::format::MODEL)
//! artifact: joints remapped to the model's own bones, smooth normals, and
//! the colour textures of the materials.
use std::collections::HashMap;

use serde::Serialize;

use super::{
    Source,
    format::{
        Alpha, Attachment, Draw, Indices, Label, MAX_SHORT_VERTICES, MODEL, Material, Metal,
        ModelRole, SkinScattering, SkinnedModel,
    },
    kit::write_skeleton,
    skins::{PaintBake, SurfaceParams, character_surface, weapon_surface},
    stickers::{self, Sticker},
};
use crate::{
    AlphaMode, Result, SourceAssetError, VtexMip,
    container::{Encoding, Mip, Section, Texture},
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
    pub(super) uvs: Vec<[f32; 2]>,
    pub(super) joints: Vec<[u8; 4]>,
    pub(super) weights: Vec<[u8; 4]>,
    pub(super) triangles: Vec<[u32; 3]>,
    pub(super) draws: Vec<Draw>,
    pub(super) materials: Vec<Material>,
    pub(super) textures: Vec<(Encoding, Vec<VtexMip>)>,
    pub(super) attach: Option<[f32; 16]>,
    pub(super) sticker_finish_masks: Vec<StickerFinishMask>,
}

/// Optional VSKM v5 texture slots for sticker-bearing weapon materials.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "camelCase")]
pub(super) struct StickerFinishMask {
    pub(super) material: usize,
    pub(super) texture: usize,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "camelCase")]
pub(super) struct ModelManifest {
    #[serde(flatten)]
    model: SkinnedModel,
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
    let normals = smooth_normals(&model.positions, &model.triangles);
    let positions = section.floats(model.positions.iter().flatten().copied())?;
    let normals = section.floats(normals.iter().flatten().copied())?;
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
        .into_iter()
        .map(|(encoding, mips)| {
            let mips = mips
                .into_iter()
                .map(|mip| {
                    let length = mip.data.len();
                    Ok(Mip {
                        width: mip.width,
                        height: mip.height,
                        offset: section.view(mip.data)?,
                        length,
                    })
                })
                .collect::<Result<_>>()?;
            Ok(Texture { encoding, mips })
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
    let mut materials = HashMap::<(&str, u32, bool), usize>::new();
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
            assembled.uvs.extend(&draw.uvs);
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
            for (triangles, decals) in variants {
                if triangles.is_empty() {
                    continue;
                }
                let material_key = (draw.material.as_str(), edge, !decals.is_empty());
                let material = if let Some(&index) = materials.get(&material_key) {
                    index
                } else {
                    let index = assembled.materials.len();
                    let (resolved, finish_mask) = material_of(
                        source,
                        &draw.material,
                        edge,
                        colour,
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
                    materials.insert(material_key, index);
                    index
                };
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
fn material_of(
    source: &Source,
    name: &str,
    edge: u32,
    colour: &impl Colour,
    decals: &[Sticker],
    indices: &mut HashMap<(String, TextureRole, u32), usize>,
    textures: &mut Vec<(Encoding, Vec<VtexMip>)>,
) -> Result<(Material, Option<usize>)> {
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
    let material = Material {
        texture: None,
        surface: super::format::SurfaceMaps::default(),
        tint: material::model_tint(&data)?,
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
    let mut bake = colour.bake(name)?;
    let decals = if surface.shader == "csgo_weapon" && alpha == Alpha::Opaque {
        decals
    } else {
        &[]
    };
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
            edge,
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
        let finish_mask = decals.finish_mask.map(|mask| {
            let index = textures.len();
            textures.push((Encoding::Rgba8, baked_levels(mask)));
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
        ));
    }
    let (baked_colour, painted_surface) = if let Some(mut bake) = bake {
        let surface = bake.surface.take();
        let index = textures.len();
        textures.push((Encoding::Rgba8, baked_levels(bake)));
        (Some(index), surface)
    } else {
        (None, None)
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
        let packed =
            weapon_surface(source.package, packed, ao_path, painted_surface, edge)?.map(|bake| {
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
        let normal = texture(normal_path, TextureRole::Normal, indices, textures)?;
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
        let params = SurfaceParams::read(&data)?;
        if params.enabled("F_ANISOTROPIC_GLOSS") {
            maps.anisotropic_gloss = texture(
                params.texture("g_tAnisoGloss"),
                // HemiOctAnisoRoughness is a compiler step on the native gloss image.
                TextureRole::Normal,
                indices,
                textures,
            )?;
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
            ..material
        },
        None,
    ))
}

/// The inverse of a bone's bind world, column major.
pub(super) fn inverse_bind_world(bones: &[Bone], bone: usize) -> [f32; 16] {
    let bind = bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let placed: Motion = world(bones.iter().map(|bone| bone.parent), &bind)[bone];
    column_major(placed.inverse().rows())
}
