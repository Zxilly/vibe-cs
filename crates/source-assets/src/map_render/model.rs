//! The LOD 0 triangle draws of a compiled model, reduced to positions, normals,
//! the two texture coordinate sets a material samples, the painted blend weights and
//! colours, and the lightmap coordinates of draws that have them. Newer models
//! describe their buffers in KV3, older ones in a binary block
//! ([`vbib`](super::vbib)). Asked to, it also reads what skins a mesh: each
//! vertex's joints and weights, and each joint's model bone and inverse bind
//! pose. Map props and player models are read here alike.
//!
//! Layout follows `ValveResourceFormat` `Model.cs`, `ModelLodInfo.cs`,
//! `VBIB.cs`, `BoneRemapTable.cs` and `GltfModelExporter.Mesh.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::HashMap;

use super::{
    MAX_TRIANGLES, invalid, items,
    pose::{Bone, Rig, model_bones},
    text, too_many_triangles, vbib,
};
use crate::{Kv3Value, Resource, Result, decode_kv3};

mod buffers;
mod decode;
mod tangent_frame;

use buffers::described;
pub(super) use buffers::{Input, Packing, Stored};
use decode::Buffers;
pub(super) use decode::painted;

/// Whether to read what skins the meshes. Maps leave it: their animated props
/// move all of a mesh alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skinning {
    Ignored,
    Read,
}

/// Where a model's blocks come from: a parsed resource, or a test fixture.
pub(crate) trait ModelBlocks {
    fn bytes(&self, index: usize) -> Result<&[u8]>;

    fn kv3(&self, index: usize) -> Result<Kv3Value> {
        decode_kv3(self.bytes(index)?)
    }
}

impl ModelBlocks for Resource<'_> {
    fn bytes(&self, index: usize) -> Result<&[u8]> {
        self.block(index)
    }
}

#[derive(Debug, Default)]
#[allow(dead_code, reason = "full Source 2 VMDL metadata")]
pub(crate) struct Model {
    /// Meshes of the most detailed level the model populates.
    pub(crate) meshes: Vec<Mesh>,
    /// Skins by name; the first is what the draw calls themselves name.
    pub(crate) material_groups: Vec<(String, Vec<String>)>,
    /// Mesh group names, in the order of the bits in the entity mask.
    pub(crate) mesh_groups: Vec<String>,
    /// What poses the skinned meshes, when the model has animations of its own.
    pub(super) rig: Option<Rig>,
    /// The model's own skeleton, read only with [`Skinning::Read`].
    pub(crate) skeleton: Vec<Bone>,
}

/// The first VMDL group names the draw materials. Every other group replaces
/// them by slot, for both world props and skinned equipment.
pub(crate) fn material_overrides<'a>(
    groups: &'a [(String, Vec<String>)],
    name: &str,
) -> HashMap<&'a str, &'a str> {
    if matches!(name, "" | "0" | "default") {
        return HashMap::new();
    }
    let Some((default, others)) = groups.split_first() else {
        return HashMap::new();
    };
    others
        .iter()
        .find(|(group, _)| group == name)
        .map(|(_, materials)| {
            default
                .1
                .iter()
                .map(String::as_str)
                .zip(materials.iter().map(String::as_str))
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug)]
#[allow(dead_code, reason = "full Source 2 VMESH metadata")]
pub(crate) struct Mesh {
    /// Index that LOD masks and material overrides refer to.
    pub(crate) index: usize,
    /// Such as `body_hd`; empty when the model does not say.
    pub(crate) name: String,
    /// Its vertices name bones, so an animation of the model moves them.
    pub(crate) skinned: bool,
    /// Part of the mesh groups that show unless an entity chooses others.
    pub(crate) shown: bool,
    /// Which mesh groups include this mesh.
    pub(crate) groups: Option<u64>,
    /// What the joints of its vertices name, by joint; read only with
    /// [`Skinning::Read`], and empty when the mesh does not say.
    pub(crate) bones: Vec<MeshBone>,
    /// Draw calls of all the mesh's scene objects, in the order that aggregate
    /// fragments and material overrides count them.
    pub(crate) draws: Vec<Draw>,
}

/// One joint of a mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MeshBone {
    /// Index into the model's skeleton.
    pub(crate) model: usize,
    /// Row major, from model space at bind into the bone's space.
    pub(crate) inverse_bind: [[f32; 4]; 3],
}

#[derive(Debug)]
pub(crate) struct Draw {
    pub(crate) material: String,
    /// sRGB colour and linear alpha.
    pub(crate) tint: [f32; 4],
    /// Only the vertices the indices reach, in model space.
    pub(crate) positions: Vec<[f32; 3]>,
    /// Authored Source 2 normals in model space, or empty.
    pub(crate) normals: Vec<[f32; 3]>,
    /// Authored tangents in model space with the bitangent sign in `w`, parallel
    /// to `positions` or empty; zero where a vertex has none.
    pub(crate) tangents: Vec<[f32; 4]>,
    /// Parallel to `positions`; zero when the draw binds no base coordinate.
    pub(crate) uvs: Vec<[f32; 2]>,
    pub(crate) has_uv: bool,
    /// Parallel to `positions`, or empty when the draw binds no second set.
    pub(crate) second_uvs: Vec<[f32; 2]>,
    /// Scalar TEXCOORD2 on skinned meshes, parallel to positions when present.
    pub(crate) sss_curvatures: Vec<f32>,
    /// Parallel to `positions` and as stored, unsigned normalised; empty when
    /// the draw is not lightmapped.
    pub(crate) lightmap_uvs: Vec<[u16; 2]>,
    /// The draw says it is lightmapped but has no coordinates to show for it.
    pub(crate) unread_lightmap_uvs: bool,
    /// Parallel to `positions`, or empty when the draw binds none.
    pub(crate) paint: Vec<[u8; 4]>,
    pub(crate) colors: Vec<[u8; 4]>,
    /// Parallel to `positions`: four joints of the mesh per vertex, empty when
    /// the vertices name none or skinning was not read.
    pub(crate) joints: Vec<[u8; 4]>,
    /// Parallel to `joints`, unsigned normalised; empty when the vertices give
    /// no weights, so that each follows its first joint alone.
    pub(crate) weights: Vec<[u8; 4]>,
    /// The index value each vertex was read at, which a stream that replaces
    /// one of the above is addressed by.
    pub(crate) sources: Vec<u32>,
    /// Vertices the draw call declares, referenced or not.
    pub(crate) vertex_count: usize,
    pub(crate) triangles: Vec<[u32; 3]>,
}

impl Draw {
    /// A draw needs its authored normals if they differ visibly from its faces.
    /// Three degrees leaves room for the error of the packed vertex formats.
    pub(super) fn has_smooth_normals(&self) -> bool {
        const COS_THREE_DEGREES: f32 = 0.998_629_5;
        if self.normals.is_empty() {
            return false;
        }
        self.triangles.iter().any(|&triangle| {
            let [first, second, third] = triangle.map(|index| self.positions[index as usize]);
            let base: [f32; 3] = std::array::from_fn(|axis| second[axis] - first[axis]);
            let side: [f32; 3] = std::array::from_fn(|axis| third[axis] - first[axis]);
            let face = std::array::from_fn::<_, 3, _>(|axis| {
                let j = (axis + 1) % 3;
                let k = (axis + 2) % 3;
                base[j] * side[k] - base[k] * side[j]
            });
            let length = face.iter().map(|value| value * value).sum::<f32>().sqrt();
            length > 0.0
                && triangle.iter().any(|&index| {
                    let normal = self.normals[index as usize];
                    normal.iter().any(|&component| component != 0.0)
                        && face.iter().zip(normal).map(|(a, b)| a * b).sum::<f32>()
                            < length * COS_THREE_DEGREES
                })
        })
    }
}

impl Model {
    pub(crate) fn parse(bytes: &[u8], skinning: Skinning) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let data = decode_kv3(resource.required(*b"DATA")?.data)?;
        let control = resource
            .unique(*b"CTRL")?
            .map(|block| decode_kv3(block.data))
            .transpose()?;
        let mut model = Self::read(&data, control.as_ref(), &resource, skinning)?;
        if skinning == Skinning::Read {
            model.skeleton = model_bones(&data)?;
        }
        if model.meshes.iter().any(|mesh| mesh.skinned) {
            model.rig = Rig::read(&data, &resource);
        }
        Ok(model)
    }

    pub(super) fn read(
        data: &Kv3Value,
        control: Option<&Kv3Value>,
        blocks: &impl ModelBlocks,
        skinning: Skinning,
    ) -> Result<Self> {
        let lod_masks = items(data, "m_refLODGroupMasks")?
            .iter()
            .map(Kv3Value::unsigned)
            .collect::<Result<Vec<_>>>()?;
        let combined = lod_masks.iter().fold(0, |all, mask| all | mask);
        let group_masks = items(data, "m_refMeshGroupMasks")?
            .iter()
            .map(Kv3Value::unsigned)
            .collect::<Result<Vec<_>>>()?;
        let default_groups = data
            .get("m_nDefaultMeshGroupMask")
            .map(Kv3Value::unsigned)
            .transpose()?;
        let mut model = Self {
            mesh_groups: items(data, "m_meshGroups")?
                .iter()
                .map(|group| group.string().map(str::to_owned))
                .collect::<Result<_>>()?,
            ..Self::default()
        };
        for group in items(data, "m_materialGroups")? {
            let materials = items(group, "m_materials")?
                .iter()
                .map(|material| material.string().map(str::to_owned))
                .collect::<Result<Vec<_>>>()?;
            model
                .material_groups
                .push((text(group, "m_name")?.to_owned(), materials));
        }
        let Some(control) = control else {
            return Ok(model);
        };
        // Every draw call copies what it references, so draw calls that repeat
        // one range must not add up to more than a map may hold.
        let mut decoded_triangles = 0_u64;
        for mesh in items(control, "embedded_meshes")? {
            let binary = mesh.get("vbib_block").is_some();
            let (index_key, data_key) = if binary {
                ("mesh_index", "data_block")
            } else {
                ("m_nMeshIndex", "m_nDataBlock")
            };
            let index = mesh.field(index_key)?.index()?;
            // A mesh without a mask entry is present at every level.
            if lod_masks
                .get(index)
                .is_some_and(|&mask| !in_lowest_level(mask, combined))
            {
                continue;
            }
            let mesh_data = blocks.kv3(mesh.field(data_key)?.index()?)?;
            let mut calls = Vec::new();
            for object in mesh_data.field("m_sceneObjects")?.array()? {
                calls.extend(object.field("m_drawCalls")?.array()?);
            }
            for call in &calls {
                let indices = call.field("m_nIndexCount")?.unsigned()?;
                decoded_triangles = decoded_triangles.saturating_add(indices / 3);
            }
            if decoded_triangles > MAX_TRIANGLES as u64 {
                return Err(too_many_triangles(decoded_triangles));
            }
            let (vertices, indices) = if binary {
                vbib::read(blocks.bytes(mesh.field("vbib_block")?.index()?)?)?
            } else {
                (
                    described(mesh, "m_vertexBuffers", blocks)?,
                    described(mesh, "m_indexBuffers", blocks)?,
                )
            };
            let skinned = vertices
                .iter()
                .flat_map(|buffer| &buffer.inputs)
                .any(|input| input.semantic.eq_ignore_ascii_case("BLENDINDICES"));
            let mut buffers = Buffers::new(vertices, indices);
            let draws = calls
                .into_iter()
                .map(|call| buffers.draw(call, skinning))
                .collect::<Result<Vec<_>>>()?;
            let shown = group_masks
                .get(index)
                .zip(default_groups)
                .is_none_or(|(&mask, default)| mask & default != 0);
            let bones = match skinning {
                Skinning::Read => mesh_bones(data, &mesh_data, index)?,
                Skinning::Ignored => Vec::new(),
            };
            model.meshes.push(Mesh {
                index,
                name: text(mesh, if binary { "name" } else { "m_Name" })?.to_owned(),
                skinned,
                shown,
                groups: group_masks.get(index).copied(),
                bones,
                draws,
            });
        }
        Ok(model)
    }
}

/// The joints of a mesh: `m_remappingTable[m_remappingTableStarts[mesh] +
/// joint]` names the model bone, the mesh's own skeleton the inverse bind pose.
fn mesh_bones(data: &Kv3Value, mesh_data: &Kv3Value, mesh: usize) -> Result<Vec<MeshBone>> {
    let Some(skeleton) = mesh_data.get("m_skeleton") else {
        return Ok(Vec::new());
    };
    let joints = items(skeleton, "m_bones")?;
    if joints.is_empty() {
        return Ok(Vec::new());
    }
    let start = items(data, "m_remappingTableStarts")?
        .get(mesh)
        .ok_or_else(|| invalid("mesh without a remapping table start"))?
        .index()?;
    let table = items(data, "m_remappingTable")?;
    joints
        .iter()
        .enumerate()
        .map(|(joint, record)| {
            let model = table
                .get(start + joint)
                .ok_or_else(|| invalid("joint outside the remapping table"))?
                .index()?;
            let m = record.field("m_invBindPose")?.vector::<12>()?;
            if m.iter().any(|value| !value.is_finite()) {
                return Err(invalid("non-finite inverse bind pose"));
            }
            Ok(MeshBone {
                model,
                inverse_bind: [
                    [m[0], m[1], m[2], m[3]],
                    [m[4], m[5], m[6], m[7]],
                    [m[8], m[9], m[10], m[11]],
                ],
            })
        })
        .collect()
}

/// Whether a LOD group mask includes the most detailed level that the combined
/// masks populate.
pub(super) const fn in_lowest_level(mask: u64, combined: u64) -> bool {
    let level = if combined == 0 {
        0
    } else {
        combined.trailing_zeros()
    };
    mask & (1 << level) != 0
}

/// A boolean member, false when absent.
fn flag(record: &Kv3Value, name: &str) -> Result<bool> {
    record.get(name).map_or(Ok(false), Kv3Value::boolean)
}

/// The semantic name of an input layout field. Older resources store it as a
/// fixed array of characters padded with zeros.
pub(super) fn semantic(field: &Kv3Value) -> Result<&str> {
    match field.get("m_pSemanticName") {
        Some(Kv3Value::Blob(bytes)) => {
            let name = bytes.split(|&byte| byte == 0).next().unwrap_or_default();
            std::str::from_utf8(name).map_err(|_| invalid("semantic name"))
        }
        _ => text(field, "m_pSemanticName"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_most_detailed_populated_level() {
        assert!(in_lowest_level(1, 0b111));
        assert!(!in_lowest_level(0b110, 0b111));
        // An empty level 0 makes level 1 the most detailed one.
        assert!(in_lowest_level(0b010, 0b110));
        assert!(!in_lowest_level(0b100, 0b110));
        assert!(in_lowest_level(255, 255));
    }
}
