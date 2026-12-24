//! Static LOD 0 draws referenced by the weapon casing particle graphs.

use serde::{Deserialize, Serialize};

use super::{loader::texture_from_vtex_mips, particles::PARTICLE_GRAPHS};
use crate::{
    Encoding, NativePoseTrack, NativeTexture, Resource, Result, SourceAssetError, VpkArchive,
    decode_kv3, decode_vtex_mask_chain, decode_vtex_mip_chain,
    map_render::model::{Model, Skinning},
    vtex::{TextureUse, decode_model_rg},
};

/// A shoot track starts a casing system at this marker. The system's
/// emitter delay is measured from the marker, not from the original shot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeCasingEvent {
    pub profile: &'static str,
    pub start_sec: f32,
    pub attachment: &'static str,
}

impl NativeCasingEvent {
    #[must_use]
    pub fn from_track(track: &NativePoseTrack) -> Option<Self> {
        track.events.iter().find_map(|event| {
            let path = event.name.strip_suffix(".vpcf")?;
            let attachment = match event.strings.get("m_config")?.as_str() {
                "shell_eject" => "shell_eject",
                "shell_eject2" => "shell_eject2",
                _ => return None,
            };
            let &(profile, _) = PARTICLE_GRAPHS.iter().find(|(_, name)| *name == path)?;
            Some(Self {
                profile,
                start_sec: event.start * track.duration,
                attachment,
            })
        })
    }
}

/// The .45 and Deagle graphs share a model. The P90 and AK share a material.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NativeCasings {
    pub models: Vec<NativeCasingModel>,
    pub materials: Vec<NativeCasingMaterial>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeCasingModel {
    pub path: String,
    pub material: usize,
    /// Source model space, with the original pivot and X along the casing.
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeCasingMaterial {
    pub path: String,
    pub color: NativeTexture,
    pub normal_roughness: NativeTexture,
    pub occlusion: NativeTexture,
    pub metalness: f32,
}

impl NativeCasings {
    pub(super) fn load(&mut self, package: &VpkArchive, path: &str) -> Result<usize> {
        if let Some(index) = self.models.iter().position(|model| model.path == path) {
            return Ok(index);
        }
        let model = Model::parse(&package.read(&format!("{path}_c"))?, Skinning::Ignored)?;
        let mut draws = model.meshes.into_iter().flat_map(|mesh| mesh.draws);
        let invalid = || SourceAssetError::InvalidResource {
            offset: 0,
            message: format!("expected one textured casing draw with a tangent frame in {path}"),
        };
        let draw = draws.next().ok_or_else(invalid)?;
        if draws.next().is_some()
            || draw.triangles.is_empty()
            || !draw.has_uv
            || draw.normals.len() != draw.positions.len()
            || draw.tangents.len() != draw.positions.len()
        {
            return Err(invalid());
        }
        let material =
            if let Some(index) = self.materials.iter().position(|m| m.path == draw.material) {
                index
            } else {
                let index = self.materials.len();
                self.materials
                    .push(NativeCasingMaterial::read(package, draw.material)?);
                index
            };
        let index = self.models.len();
        self.models.push(NativeCasingModel {
            path: path.to_owned(),
            material,
            positions: draw.positions,
            normals: draw.normals,
            tangents: draw.tangents,
            uvs: draw.uvs,
            triangles: draw.triangles,
        });
        Ok(index)
    }
}

impl NativeCasingMaterial {
    fn read(package: &VpkArchive, path: String) -> Result<Self> {
        let bytes = package.read(&format!("{path}_c"))?;
        let data = decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data)?;
        let param = |list, name| {
            data.field(list)?
                .array()?
                .iter()
                .find(|p| p.get("m_name").and_then(|v| v.string().ok()) == Some(name))
                .ok_or_else(|| SourceAssetError::InvalidResource {
                    offset: 0,
                    message: format!("missing {name} in {path}"),
                })
        };
        let texture = |name| {
            let name = param("m_textureParams", name)?
                .field("m_pValue")?
                .string()?;
            package.read(&format!("{name}_c"))
        };
        let color = decode_vtex_mip_chain(&texture("g_tColor")?, 256)?;
        let normal = decode_model_rg(&texture("g_tNormal")?, 512, TextureUse::NormalRoughness)?;
        let ao = decode_vtex_mask_chain(&texture("g_tAmbientOcclusion")?, 256)?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "VMAT float parameters use single precision"
        )]
        let metalness = param("m_floatParams", "g_flMetalness")?
            .field("m_flValue")?
            .float()? as f32;
        Ok(Self {
            path,
            color: texture_from_vtex_mips(Encoding::of_vtex(color.encoding), color.mips),
            normal_roughness: texture_from_vtex_mips(
                Encoding::of_vtex(normal.encoding),
                normal.mips,
            ),
            occlusion: texture_from_vtex_mips(Encoding::R8, ao),
            metalness,
        })
    }
}
