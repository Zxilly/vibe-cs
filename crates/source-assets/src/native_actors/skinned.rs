//! In-memory CS2 skinned model assembly: joint remapping, welded smooth normals,
//! full Source 2 character/weapon PBR material parameters, paint/glove/sticker
//! baking, and direct conversion into [`NativeSkinnedModel`].

mod material;
mod material_params;
mod mesh;
mod surface_features;
#[cfg(test)]
mod surface_features_tests;
#[cfg(test)]
mod survey;

use std::collections::HashMap;

#[cfg(test)]
pub(super) use mesh::smooth_normals;
pub(super) use mesh::{Assembled, baked_levels};

use super::{
    Source, model_invalid,
    skins::PaintBake,
    stickers::{self, Sticker},
    types::NativeActorDraw,
};
use crate::{
    Result,
    map_render::{
        model::{Mesh, Model},
        pose::{Bone, Motion, world},
    },
};
use material::material_of;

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
        return Err(model_invalid("model without a skeleton"));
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
                .ok_or_else(|| model_invalid(format!("attachment joint {name} missing from agent")))
        };
        let joint = |joint: u8| -> Result<u8> {
            let bone = mesh.bones.get(usize::from(joint)).ok_or_else(|| {
                model_invalid(format!("joint {joint} outside mesh {}", mesh.name))
            })?;
            u8::try_from(joint_model(bone.model)?)
                .map_err(|_| model_invalid("more bones than a byte names"))
        };
        if !rigid {
            for bone in &mesh.bones {
                let slot = inverse_binds
                    .get_mut(joint_model(bone.model)?)
                    .ok_or_else(|| model_invalid("joint outside the model's skeleton"))?;
                *slot = bone.inverse_bind;
            }
        }
        for draw in &mesh.draws {
            if draw.triangles.is_empty() || draw.positions.is_empty() {
                continue;
            }
            let base = u32::try_from(assembled.positions.len())
                .map_err(|_| model_invalid("vertex count"))?;
            assembled.positions.extend(&draw.positions);
            if draw.sss_curvatures.is_empty() {
                assembled
                    .sss_curvatures
                    .resize(assembled.positions.len(), None);
            } else {
                assembled
                    .sss_curvatures
                    .extend(draw.sss_curvatures.iter().copied().map(Some));
            }
            assembled
                .normals
                .extend((0..draw.positions.len()).map(|vertex| draw.normals.get(vertex).copied()));
            // Positions and normals are copied untransformed, so authored tangents (model
            // space, bitangent sign in `w`) are too.
            if draw.tangents.len() == draw.positions.len() {
                assembled.has_tangents = true;
                assembled.tangents.extend(&draw.tangents);
            } else {
                assembled
                    .tangents
                    .extend(std::iter::repeat_n([0.0; 4], draw.positions.len()));
            }
            if draw.second_uvs.len() == draw.positions.len() {
                assembled.has_uvs2 = true;
                assembled.uvs2.extend(&draw.second_uvs);
            } else {
                assembled
                    .uvs2
                    .extend(std::iter::repeat_n([0.0, 0.0], draw.positions.len()));
            }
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
                    let (mat, uv) = material_of(
                        source,
                        &draw.material,
                        draw.tint,
                        edge,
                        paint,
                        decals,
                        &mut textures,
                        &mut assembled.textures,
                    )?;
                    assembled.materials.push(mat);
                    materials.insert(material_key, (index, uv));
                    (index, uv)
                };
                resolved[variant] = Some((material, uv));
            }
            for ((triangles, _), material) in variants.into_iter().zip(resolved) {
                let Some((material, uv)) = material else {
                    continue;
                };
                uv_transform = Some(uv);
                let first_index = u32::try_from(assembled.triangles.len() * 3)
                    .map_err(|_| model_invalid("index count overflow"))?;
                assembled.triangles.extend(
                    triangles
                        .iter()
                        .map(|triangle| triangle.map(|index| index + base)),
                );
                let index_count = u32::try_from(triangles.len() * 3)
                    .map_err(|_| model_invalid("draw index count overflow"))?;
                match assembled.draws.last_mut() {
                    Some(last)
                        if last.material == material
                            && last.first_index + last.index_count == first_index =>
                    {
                        last.index_count += index_count;
                    }
                    _ => assembled.draws.push(NativeActorDraw {
                        first_index,
                        index_count,
                        material,
                    }),
                }
            }
            let (scale, offset) = uv_transform.expect("a nonempty draw has a material");
            for v in 0..draw.positions.len() {
                let raw_uv = draw.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
                assembled.uvs.push([
                    raw_uv[0] * scale[0] + offset[0],
                    raw_uv[1] * scale[1] + offset[1],
                ]);
            }
        }
    }
    if assembled.triangles.is_empty() {
        return Err(model_invalid("nothing to draw"));
    }
    assembled.inverse_binds = inverse_binds;
    Ok(assembled)
}

/// The inverse of a bone's bind world matrix in row-major 3x4 Source space.
pub(super) fn inverse_bind_world_rows(bones: &[Bone], bone: usize) -> [[f32; 4]; 3] {
    let bind = bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let placed: Motion = world(bones.iter().map(|bone| bone.parent), &bind)[bone];
    placed.inverse().rows()
}
