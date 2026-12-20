//! In-memory assembled geometry buffer, seam-welded fallback normals, and texture mip helpers.

use std::collections::HashMap;

use crate::{
    Encoding, NativeMip, NativeTexture, VtexMip,
    map_render::pose::Bone,
    native_actors::{
        skins::PaintBake,
        types::{
            NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeBoneTransform,
            NativeModelAttachment, NativeModelRole, NativeSkinnedModel,
        },
    },
};

const IDENTITY_3X4: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// In-memory assembled model prior to final normal smoothing and index flattening.
#[derive(Debug)]
pub(in crate::native_actors) struct Assembled {
    pub(in crate::native_actors) ao_capsules: Vec<crate::NativeAoCapsule>,
    pub(in crate::native_actors) twist_constraints: Vec<crate::NativeTwistConstraint>,
    pub(in crate::native_actors) role: NativeModelRole,
    pub(in crate::native_actors) model_path: String,
    pub(in crate::native_actors) rig: Option<String>,
    pub(in crate::native_actors) attachments: Vec<NativeModelAttachment>,
    pub(in crate::native_actors) bones: Vec<Bone>,
    /// Per bone, row major 3x4.
    pub(in crate::native_actors) inverse_binds: Vec<[[f32; 4]; 3]>,
    pub(in crate::native_actors) positions: Vec<[f32; 3]>,
    pub(in crate::native_actors) sss_curvatures: Vec<Option<f32>>,
    pub(in crate::native_actors) normals: Vec<Option<[f32; 3]>>,
    /// Authored tangents (bitangent sign in `w`), zero where a draw had none.
    pub(in crate::native_actors) tangents: Vec<[f32; 4]>,
    pub(in crate::native_actors) has_tangents: bool,
    pub(in crate::native_actors) uvs: Vec<[f32; 2]>,
    pub(in crate::native_actors) uvs2: Vec<[f32; 2]>,
    pub(in crate::native_actors) has_uvs2: bool,
    pub(in crate::native_actors) joints: Vec<[u8; 4]>,
    pub(in crate::native_actors) weights: Vec<[u8; 4]>,
    pub(in crate::native_actors) triangles: Vec<[u32; 3]>,
    pub(in crate::native_actors) draws: Vec<NativeActorDraw>,
    pub(in crate::native_actors) materials: Vec<NativeActorMaterial>,
    pub(in crate::native_actors) textures: Vec<NativeTexture>,
    pub(in crate::native_actors) attach_inv_bind: [[f32; 4]; 3],
}

impl Default for Assembled {
    fn default() -> Self {
        Self {
            role: NativeModelRole::ThirdPerson,
            ao_capsules: Vec::new(),
            twist_constraints: Vec::new(),
            model_path: String::new(),
            rig: None,
            attachments: Vec::new(),
            bones: Vec::new(),
            inverse_binds: Vec::new(),
            positions: Vec::new(),
            sss_curvatures: Vec::new(),
            normals: Vec::new(),
            tangents: Vec::new(),
            has_tangents: false,
            uvs: Vec::new(),
            uvs2: Vec::new(),
            has_uvs2: false,
            joints: Vec::new(),
            weights: Vec::new(),
            triangles: Vec::new(),
            draws: Vec::new(),
            materials: Vec::new(),
            textures: Vec::new(),
            attach_inv_bind: IDENTITY_3X4,
        }
    }
}

impl Assembled {
    /// Finalizes assembled geometry, computes welded smooth fallback normals
    /// across seams where authored normals are absent, and produces [`NativeSkinnedModel`].
    pub(in crate::native_actors) fn into_model(self) -> NativeSkinnedModel {
        let vertices = self.positions.len();
        let fallback = (self.normals.len() != vertices || self.normals.iter().any(Option::is_none))
            .then(|| smooth_normals(&self.positions, &self.triangles));
        let normals = (0..vertices)
            .map(|vertex| {
                self.normals
                    .get(vertex)
                    .copied()
                    .flatten()
                    .unwrap_or_else(|| fallback.as_ref().expect("missing authored normal")[vertex])
            })
            .collect();
        let bones = self
            .bones
            .into_iter()
            .map(|bone| NativeActorBone {
                name: bone.name,
                parent: bone.parent,
                bind: NativeBoneTransform::from(bone.bind),
            })
            .collect();
        let mut indices = Vec::with_capacity(self.triangles.len() * 3);
        for [a, b, c] in self.triangles {
            indices.push(a);
            indices.push(b);
            indices.push(c);
        }
        let uvs2 = if self.has_uvs2 { self.uvs2 } else { Vec::new() };
        let tangents = if self.has_tangents {
            // Vertices appended without an authored stream (accessory parts) keep a zero
            // tangent, which the renderer reads as "derive the frame from UVs".
            let mut tangents = self.tangents;
            tangents.resize(vertices, [0.0; 4]);
            tangents
        } else {
            Vec::new()
        };
        NativeSkinnedModel {
            ao_capsules: self.ao_capsules,
            twist_constraints: self.twist_constraints,
            role: self.role,
            model_path: self.model_path,
            rig: self.rig,
            attachments: self.attachments,
            bones,
            inverse_binds: self.inverse_binds,
            positions: self.positions,
            sss_curvatures: self.sss_curvatures,
            normals,
            tangents,
            uvs: self.uvs,
            uvs2,
            joints: self.joints,
            weights: self.weights,
            indices,
            draws: self.draws,
            materials: self.materials,
            textures: self.textures,
            attach_inv_bind: self.attach_inv_bind,
            thrown_bones: Vec::new(),
        }
    }
}

/// Normals smoothed over vertices that lie at the same position, whatever draw
/// or UV seam split them.
pub(in crate::native_actors) fn smooth_normals(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
) -> Vec<[f32; 3]> {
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
    let mut acc = vec![[0.0_f32; 3]; welded.len()];
    for &[a, b, c] in triangles {
        let (Some(&wa), Some(&wb), Some(&wc)) = (
            place.get(a as usize),
            place.get(b as usize),
            place.get(c as usize),
        ) else {
            continue;
        };
        let (pa, pb, pc) = (
            welded[wa as usize],
            welded[wb as usize],
            welded[wc as usize],
        );
        let ab = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let ac = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
        let n = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        for idx in [wa as usize, wb as usize, wc as usize] {
            acc[idx][0] += n[0];
            acc[idx][1] += n[1];
            acc[idx][2] += n[2];
        }
    }
    for n in &mut acc {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 1e-6 {
            n[0] /= len;
            n[1] /= len;
            n[2] /= len;
        } else {
            *n = [0.0, 0.0, 1.0];
        }
    }
    place.iter().map(|&at| acc[at as usize]).collect()
}

/// The levels of a bake as a [`VtexMip`] chain.
pub(in crate::native_actors) fn baked_levels(bake: PaintBake) -> Vec<VtexMip> {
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

pub(super) fn native_texture(encoding: Encoding, mips: Vec<VtexMip>) -> NativeTexture {
    NativeTexture {
        linear: false,
        encoding,
        mips: mips
            .into_iter()
            .map(|m| NativeMip {
                width: m.width,
                height: m.height,
                data: m.data,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tangent_tests {
    use super::Assembled;

    fn triangle() -> Assembled {
        Assembled {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![Some([0.0, 0.0, 1.0]); 3],
            uvs: vec![[0.0, 0.0]; 3],
            joints: vec![[0; 4]; 3],
            weights: vec![[255, 0, 0, 0]; 3],
            triangles: vec![[0, 1, 2]],
            ..Assembled::default()
        }
    }

    #[test]
    fn authored_tangents_reach_the_model_and_appended_vertices_stay_zero() {
        let mut assembled = triangle();
        assembled.has_tangents = true;
        // Two drawn vertices carried tangents; the third was appended without a stream.
        assembled.tangents = vec![[0.0, 1.0, 0.0, -1.0], [1.0, 0.0, 0.0, 1.0]];
        let model = assembled.into_model();
        assert_eq!(
            model.tangents,
            vec![[0.0, 1.0, 0.0, -1.0], [1.0, 0.0, 0.0, 1.0], [0.0; 4]]
        );
    }

    #[test]
    fn models_without_an_authored_stream_have_no_tangents() {
        let mut assembled = triangle();
        assembled.tangents = vec![[0.0; 4]; 3];
        assert_eq!(assembled.into_model().tangents, Vec::<[f32; 4]>::new());
    }

    #[test]
    fn preserves_authored_zero_curvature_and_absent_streams() {
        let mut assembled = triangle();
        assembled.sss_curvatures = vec![Some(0.0), Some(0.25), None];
        assert_eq!(
            assembled.into_model().sss_curvatures,
            [Some(0.0), Some(0.25), None]
        );
    }
}
