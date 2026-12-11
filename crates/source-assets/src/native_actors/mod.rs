//! Direct in-memory CS2 agent, weapon, and animation clip loader for `vibe-cs-renderer`.
//!
//! Reads third-person agent models (CT SAS, T Phoenix), third-person weapon models (AK-47, M4A4,
//! M4A1-S, AWP, pistols, SMGs, knives, C4, grenades), and Animgraph2 skeleton/clips directly from
//! `pak01_dir.vpk` with zero intermediate `.vskm`/`.vpkt` container serialization.

mod nm;

use std::collections::HashMap;

use rayon::prelude::*;

use crate::{
    AlphaMode, Cs2AssetStore, Encoding, NativeMip, NativeTexture, Resource, Result,
    SourceAssetError, VpkArchive,
    cosmetics::{ITEMS_GAME_PATH, KvValue, decode_catalog_text, parse_key_values},
    decode_kv3, decode_vtex_mask_chain, decode_vtex_mip_chain,
    map_render::{
        model::{Mesh, Model, Skinning},
        pose::{Motion, world},
    },
    material::{self, ResolvedMaterial},
    read_compiled_resource,
    vtex::{TextureUse, decode_model_rg, decode_vtex_linear_chain},
};

const WORLD_SKELETON: &str = "animation/skeletons/characters/worldmodel.vnmskel";
const DEFAULT_CT_AGENT_ID: u16 = 5037; // ctm_sas
const DEFAULT_T_AGENT_ID: u16 = 5036; // tm_phoenix
const FALLBACK_CT_MODEL: &str = "agents/models/ctm_sas/ctm_sas.vmdl";
const FALLBACK_T_MODEL: &str = "agents/models/tm_phoenix/tm_phoenix.vmdl";

const AGENT_TEX_EDGE: u32 = 512;
const WEAPON_TEX_EDGE: u32 = 256;

/// Essential CS2 animation clips loaded directly from `pak01_dir.vpk`.
const STANDARD_CLIPS: &[(&str, &str)] = &[
    (
        "idle_rifle",
        "animation/anims/world/rifle/_default_rifle/idle_rifle.vnmclip",
    ),
    (
        "idle_crouch_rifle",
        "animation/anims/world/rifle/_default_rifle/idle_crouch_rifle.vnmclip",
    ),
    (
        "run_rifle",
        "animation/anims/world/rifle/_default_rifle/run_n_rifle.vnmclip",
    ),
    (
        "idle_pistol",
        "animation/anims/world/pistol/_default_pistol/idle_pistol.vnmclip",
    ),
    (
        "idle_crouch_pistol",
        "animation/anims/world/pistol/_default_pistol/idle_crouch_pistol.vnmclip",
    ),
    (
        "run_pistol",
        "animation/anims/world/pistol/_default_pistol/run_n_pistol.vnmclip",
    ),
    (
        "idle_knife",
        "animation/anims/world/knife/_default_knife/idle_knife.vnmclip",
    ),
    (
        "idle_crouch_knife",
        "animation/anims/world/knife/_default_knife/idle_crouch_knife.vnmclip",
    ),
    (
        "run_knife",
        "animation/anims/world/knife/_default_knife/run_n_knife.vnmclip",
    ),
    (
        "death",
        "animation/anims/world/rifle/_default_rifle/death_chest_a.vnmclip",
    ),
];

/// Competitive CS2 weapons and equipment preloaded for third-person player hands & C4.
const STANDARD_WEAPONS: &[&str] = &[
    "weapon_ak47",
    "weapon_m4a1",
    "weapon_m4a1_silencer",
    "weapon_awp",
    "weapon_usp_silencer",
    "weapon_hkp2000",
    "weapon_glock",
    "weapon_deagle",
    "weapon_p250",
    "weapon_fiveseven",
    "weapon_tec9",
    "weapon_cz75a",
    "weapon_elite",
    "weapon_mp9",
    "weapon_mac10",
    "weapon_mp7",
    "weapon_mp5sd",
    "weapon_ump45",
    "weapon_p90",
    "weapon_galilar",
    "weapon_famas",
    "weapon_sg556",
    "weapon_aug",
    "weapon_ssg08",
    "weapon_xm1014",
    "weapon_mag7",
    "weapon_nova",
    "weapon_taser",
    "weapon_knife",
    "weapon_knife_t",
    "weapon_c4",
    "weapon_smokegrenade",
    "weapon_flashbang",
    "weapon_hegrenade",
    "weapon_molotov",
    "weapon_incgrenade",
    "weapon_decoy",
];

#[derive(Debug, Clone, Copy)]
pub struct NativeBoneTransform {
    pub rotation: [f32; 4],
    pub translation: [f32; 3],
    pub scale: f32,
}

impl From<Motion> for NativeBoneTransform {
    fn from(m: Motion) -> Self {
        Self {
            rotation: m.rotation,
            translation: m.translation,
            scale: m.scale,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeActorBone {
    pub name: String,
    pub parent: Option<usize>,
    pub bind: NativeBoneTransform,
}

#[derive(Debug, Clone)]
pub struct NativeActorMaterial {
    pub albedo: Option<usize>,
    pub normal: Option<usize>,
    pub ao: Option<usize>,
    pub ao_channel: u8,
    pub alpha_cutout: bool,
    pub alpha_cutoff: f32,
    pub two_sided: bool,
    pub metalness: f32,
    pub reflectance: f32,
    pub tint: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct NativeActorDraw {
    pub first_index: u32,
    pub index_count: u32,
    pub material: usize,
}

/// Complete in-memory CS2 skinned (or rigid weapon) model with GPU-ready BC textures.
#[derive(Debug, Clone)]
pub struct NativeSkinnedModel {
    pub bones: Vec<NativeActorBone>,
    /// Per-bone inverse bind matrix in Source space (row-major 3x4).
    pub inverse_binds: Vec<[[f32; 4]; 3]>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub joints: Vec<[u8; 4]>,
    pub weights: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub draws: Vec<NativeActorDraw>,
    pub materials: Vec<NativeActorMaterial>,
    pub textures: Vec<NativeTexture>,
    /// For weapons: inverse bind of the weapon's root/hand bone (row-major 3x4) to snap into `weapon_hand_r`.
    pub attach_inv_bind: [[f32; 4]; 3],
}

#[derive(Debug, Clone)]
pub struct NativePoseClip {
    pub duration: f32,
    /// `frames[frame_idx][skeleton_bone_idx]` in parent-local Source coordinates.
    pub frames: Vec<Vec<NativeBoneTransform>>,
}

/// Ready-to-upload CS2 agents, weapons, and animation clips loaded directly from `pak01_dir.vpk`.
#[derive(Debug)]
pub struct NativeActorPack {
    pub skeleton_names: Vec<String>,
    pub skeleton_parents: Vec<Option<usize>>,
    pub skeleton_bind: Vec<NativeBoneTransform>,
    pub clips: HashMap<String, NativePoseClip>,
    pub ct_agent: NativeSkinnedModel,
    pub t_agent: NativeSkinnedModel,
    pub weapons: HashMap<String, NativeSkinnedModel>,
}

impl Cs2AssetStore {
    /// Loads real CS2 CT/T agent models, competitive 3D weapon models, and Animgraph2 clips
    /// directly from the local `pak01_dir.vpk` into memory for `vibe-cs-renderer`.
    pub fn load_native_actor_pack(&self) -> Result<NativeActorPack> {
        let package = self
            .package()
            .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".to_owned()))?;

        // 1. Parse `items_game.txt` for canonical CT SAS, T Phoenix, and weapon `model_player` paths.
        let model_paths = resolve_item_model_paths(&package).unwrap_or_default();
        let ct_path = model_paths
            .by_id
            .get(&DEFAULT_CT_AGENT_ID)
            .cloned()
            .unwrap_or_else(|| FALLBACK_CT_MODEL.to_owned());
        let t_path = model_paths
            .by_id
            .get(&DEFAULT_T_AGENT_ID)
            .cloned()
            .unwrap_or_else(|| FALLBACK_T_MODEL.to_owned());

        // 2. Read Animgraph2 worldmodel skeleton and core stance/locomotion clips.
        let skel_bytes = read_compiled_resource(&[&package], WORLD_SKELETON)?;
        let skel = nm::Skeleton::read(&skel_bytes)?;
        let clip_pairs: Vec<(String, NativePoseClip)> = STANDARD_CLIPS
            .par_iter()
            .filter_map(|&(key, path)| {
                let bytes = read_compiled_resource(&[&package], path).ok()?;
                let clip = nm::Clip::read(&bytes).ok()?;
                if clip.frames.is_empty() {
                    return None;
                }
                let frames = clip
                    .frames
                    .into_iter()
                    .map(|frame| frame.into_iter().map(NativeBoneTransform::from).collect())
                    .collect();
                Some((
                    key.to_owned(),
                    NativePoseClip {
                        duration: clip.duration.max(0.01),
                        frames,
                    },
                ))
            })
            .collect();
        let clips: HashMap<String, NativePoseClip> = clip_pairs.into_iter().collect();

        // 3. Load CT & T third-person agent models in parallel.
        let (ct_res, t_res) = rayon::join(
            || load_agent_model(&package, &ct_path),
            || load_agent_model(&package, &t_path),
        );
        let ct_agent = ct_res?;
        let t_agent = t_res?;

        // 4. Load standard CS2 third-person world weapons in parallel (skipping any missing gracefully).
        let weapon_targets: Vec<(&str, String)> = STANDARD_WEAPONS
            .iter()
            .filter_map(|&name| {
                let path = model_paths.by_name.get(name)?.clone();
                Some((name, path))
            })
            .collect();
        let weapons: HashMap<String, NativeSkinnedModel> = weapon_targets
            .par_iter()
            .filter_map(|(name, path)| {
                let model = load_weapon_model(&package, path).ok()?;
                Some(((*name).to_owned(), model))
            })
            .collect();

        Ok(NativeActorPack {
            skeleton_names: skel.names,
            skeleton_parents: skel.parents,
            skeleton_bind: skel
                .bind
                .into_iter()
                .map(NativeBoneTransform::from)
                .collect(),
            clips,
            ct_agent,
            t_agent,
            weapons,
        })
    }
}

#[derive(Default)]
struct ResolvedItemModels {
    by_id: HashMap<u16, String>,
    by_name: HashMap<String, String>,
}

fn resolve_item_model_paths(package: &VpkArchive) -> Result<ResolvedItemModels> {
    let bytes = package.read(ITEMS_GAME_PATH)?;
    let text = decode_catalog_text(&bytes)?;
    let root = parse_key_values(&text)?;
    let Some(items_game) = root.child("items_game") else {
        return Ok(ResolvedItemModels::default());
    };
    let prefabs = items_game.child("prefabs").and_then(KvValue::object);
    let Some(items) = items_game.child("items").and_then(KvValue::object) else {
        return Ok(ResolvedItemModels::default());
    };

    let mut out = ResolvedItemModels::default();
    for (id_str, item) in items {
        let Some(name) = item.child("name").and_then(KvValue::text) else {
            continue;
        };
        let Some(model_player) = resolve_kv_field(item, prefabs, "model_player", 0) else {
            continue;
        };
        let normalized = model_player.replace('\\', "/");
        if let Ok(id) = id_str.parse::<u16>() {
            out.by_id.insert(id, normalized.clone());
        }
        out.by_name.entry(name.to_owned()).or_insert(normalized);
    }
    Ok(out)
}

fn resolve_kv_field<'a>(
    node: &'a KvValue,
    prefabs: Option<&'a std::collections::BTreeMap<String, KvValue>>,
    field: &str,
    depth: usize,
) -> Option<&'a str> {
    if depth > 12 {
        return None;
    }
    if let Some(val) = node.child(field).and_then(KvValue::text)
        && !val.is_empty()
    {
        return Some(val);
    }
    let prefabs = prefabs?;
    let prefab_list = node.child("prefab").and_then(KvValue::text)?;
    for prefab_name in prefab_list.split_whitespace() {
        if let Some(prefab) = prefabs.get(prefab_name)
            && let Some(val) = resolve_kv_field(prefab, Some(prefabs), field, depth + 1)
        {
            return Some(val);
        }
    }
    None
}

fn mesh_group_bit(model: &Model, name: &str) -> u64 {
    model
        .mesh_groups
        .iter()
        .take(64)
        .position(|g| g.rsplit_once("#&").map_or(g.as_str(), |(_, label)| label) == name)
        .map_or(0, |idx| 1u64 << idx)
}

fn load_agent_model(package: &VpkArchive, model_path: &str) -> Result<NativeSkinnedModel> {
    let bytes = read_compiled_resource(&[package], model_path)?;
    let model = Model::parse(&bytes, Skinning::Read)?;
    let tp_group = mesh_group_bit(&model, "thirdperson_default");
    let meshes: Vec<&Mesh> = model
        .meshes
        .iter()
        .filter(|m| {
            if tp_group != 0
                && let Some(mask) = m.groups
            {
                return (mask & tp_group) != 0;
            }
            m.shown
        })
        .collect();
    assemble_native_model(package, &model, &meshes, false, AGENT_TEX_EDGE)
}

fn load_weapon_model(package: &VpkArchive, model_path: &str) -> Result<NativeSkinnedModel> {
    let bytes = read_compiled_resource(&[package], model_path)?;
    let model = Model::parse(&bytes, Skinning::Read)?;
    let has_hd = model.meshes.iter().any(|m| m.name == "body_hd");
    let meshes: Vec<&Mesh> = model
        .meshes
        .iter()
        .filter(|m| {
            if has_hd {
                m.name == "body_hd" || (m.shown && m.name != "body_legacy")
            } else {
                m.shown
            }
        })
        .collect();
    let selected = if meshes.is_empty() {
        model.meshes.iter().take(1).collect()
    } else {
        meshes
    };
    assemble_native_model(package, &model, &selected, true, WEAPON_TEX_EDGE)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TexRole {
    Albedo,
    Normal,
    Ao,
}

fn assemble_native_model(
    package: &VpkArchive,
    model: &Model,
    meshes: &[&Mesh],
    rigid: bool,
    max_edge: u32,
) -> Result<NativeSkinnedModel> {
    let bones: Vec<NativeActorBone> = if model.skeleton.is_empty() {
        vec![NativeActorBone {
            name: "root".to_owned(),
            parent: None,
            bind: NativeBoneTransform {
                rotation: [0.0, 0.0, 0.0, 1.0],
                translation: [0.0, 0.0, 0.0],
                scale: 1.0,
            },
        }]
    } else {
        model
            .skeleton
            .iter()
            .map(|b| NativeActorBone {
                name: b.name.clone(),
                parent: b.parent,
                bind: b.bind.into(),
            })
            .collect()
    };

    let bind_motions: Vec<Motion> = bones
        .iter()
        .map(|b| Motion {
            rotation: b.bind.rotation,
            translation: b.bind.translation,
            scale: b.bind.scale,
        })
        .collect();
    let bind_world = world(bones.iter().map(|b| b.parent), &bind_motions);
    let mut inverse_binds: Vec<[[f32; 4]; 3]> =
        bind_world.iter().map(|m| m.inverse().rows()).collect();

    // Compute weapon attach inverse bind matrix (bone named "weapon_hand_r" / "weapon" / root).
    let attach_bone_idx = bones
        .iter()
        .position(|b| {
            b.name.eq_ignore_ascii_case("weapon_hand_r")
                || b.name.eq_ignore_ascii_case("wpnhand_r")
                || b.name.eq_ignore_ascii_case("weapon")
        })
        .unwrap_or(0);
    let attach_inv_bind = bind_world.get(attach_bone_idx).map_or(
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
        |m| m.inverse().rows(),
    );

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut joints = Vec::new();
    let mut weights = Vec::new();
    let mut indices = Vec::new();
    let mut draws = Vec::new();
    let mut materials = Vec::new();
    let mut textures = Vec::new();
    let mut mat_cache: HashMap<String, (usize, [f32; 2], [f32; 2])> = HashMap::new();
    let mut tex_cache: HashMap<(String, TexRole), usize> = HashMap::new();

    for &mesh in meshes {
        if !rigid {
            for mb in &mesh.bones {
                if let Some(slot) = inverse_binds.get_mut(mb.model) {
                    *slot = mb.inverse_bind;
                }
            }
        }
        for draw in &mesh.draws {
            if draw.triangles.is_empty() || draw.positions.is_empty() {
                continue;
            }
            // Skip decorative label/sticker overlays that have no base surface.
            if draw.material.contains("stattrak") || draw.material.contains("nametag") {
                continue;
            }
            let (mat_idx, uv_scale, uv_offset) =
                if let Some(&cached) = mat_cache.get(&draw.material) {
                    cached
                } else {
                    let Ok((mat, scale, offset)) = resolve_actor_material(
                        package,
                        &draw.material,
                        draw.tint,
                        max_edge,
                        &mut tex_cache,
                        &mut textures,
                    ) else {
                        continue;
                    };
                    let idx = materials.len();
                    materials.push(mat);
                    mat_cache.insert(draw.material.clone(), (idx, scale, offset));
                    (idx, scale, offset)
                };

            let base_vert =
                u32::try_from(positions.len()).map_err(|_| SourceAssetError::InvalidResource {
                    offset: 0,
                    message: "actor vertex count overflow".to_owned(),
                })?;
            let computed_normals = if draw.normals.len() == draw.positions.len() {
                None
            } else {
                Some(compute_flat_smooth_normals(
                    &draw.positions,
                    &draw.triangles,
                ))
            };

            for v in 0..draw.positions.len() {
                positions.push(draw.positions[v]);
                let n = computed_normals
                    .as_ref()
                    .map_or_else(|| draw.normals[v], |cn| cn[v]);
                normals.push(n);
                let raw_uv = draw.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
                uvs.push([
                    raw_uv[0] * uv_scale[0] + uv_offset[0],
                    raw_uv[1] * uv_scale[1] + uv_offset[1],
                ]);

                if rigid {
                    joints.push([0, 0, 0, 0]);
                    weights.push([255, 0, 0, 0]);
                } else {
                    let raw_j = draw.joints.get(v).copied().unwrap_or([0; 4]);
                    let raw_w = draw.weights.get(v).copied().unwrap_or([255, 0, 0, 0]);
                    let mut mapped_j = [0u8; 4];
                    for slot in 0..4 {
                        if raw_w[slot] > 0
                            && let Some(mb) = mesh.bones.get(usize::from(raw_j[slot]))
                            && let Ok(bone_u8) = u8::try_from(mb.model)
                        {
                            mapped_j[slot] = bone_u8;
                        }
                    }
                    joints.push(mapped_j);
                    weights.push(raw_w);
                }
            }

            let first_index =
                u32::try_from(indices.len()).map_err(|_| SourceAssetError::InvalidResource {
                    offset: 0,
                    message: "actor index count overflow".to_owned(),
                })?;
            for &[a, b, c] in &draw.triangles {
                indices.push(base_vert + a);
                indices.push(base_vert + b);
                indices.push(base_vert + c);
            }
            let index_count = u32::try_from(draw.triangles.len() * 3).map_err(|_| {
                SourceAssetError::InvalidResource {
                    offset: 0,
                    message: "actor draw index count overflow".to_owned(),
                }
            })?;
            draws.push(NativeActorDraw {
                first_index,
                index_count,
                material: mat_idx,
            });
        }
    }

    if indices.is_empty() {
        return Err(SourceAssetError::InvalidResource {
            offset: 0,
            message: "actor model has no drawable triangles".to_owned(),
        });
    }

    Ok(NativeSkinnedModel {
        bones,
        inverse_binds,
        positions,
        normals,
        uvs,
        joints,
        weights,
        indices,
        draws,
        materials,
        textures,
        attach_inv_bind,
    })
}

fn resolve_actor_material(
    package: &VpkArchive,
    mat_path: &str,
    instance_tint: [f32; 4],
    max_edge: u32,
    tex_cache: &mut HashMap<(String, TexRole), usize>,
    textures: &mut Vec<NativeTexture>,
) -> Result<(NativeActorMaterial, [f32; 2], [f32; 2])> {
    let raw = read_compiled_resource(&[package], mat_path)?;
    let data = decode_kv3(Resource::parse(&raw)?.required(*b"DATA")?.data)?;
    let surface = match material::resolve(mat_path, Some(&data))? {
        ResolvedMaterial::Surface(s) => s,
        ResolvedMaterial::Skip(_) => {
            return Err(SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("skipped actor material {mat_path}"),
            });
        }
    };

    let mut load_tex = |path: &str, role: TexRole| -> Option<usize> {
        let key = (path.to_owned(), role);
        if let Some(&idx) = tex_cache.get(&key) {
            return Some(idx);
        }
        let bytes = read_compiled_resource(&[package], path).ok()?;
        let (encoding, mips) = match role {
            TexRole::Albedo => {
                let chain = decode_vtex_mip_chain(&bytes, max_edge).ok()?;
                (Encoding::of_vtex(chain.encoding), chain.mips)
            }
            TexRole::Normal => {
                let chain = decode_model_rg(&bytes, max_edge, TextureUse::NormalRoughness).ok()?;
                (Encoding::of_vtex(chain.encoding), chain.mips)
            }
            TexRole::Ao => {
                if let Ok(chain) = decode_vtex_linear_chain(&bytes, max_edge) {
                    (Encoding::of_vtex(chain.encoding), chain.mips)
                } else {
                    let mips = decode_vtex_mask_chain(&bytes, max_edge).ok()?;
                    (Encoding::R8, mips)
                }
            }
        };
        let idx = textures.len();
        textures.push(NativeTexture {
            encoding,
            mips: mips
                .into_iter()
                .map(|m| NativeMip {
                    width: m.width,
                    height: m.height,
                    data: m.data,
                })
                .collect(),
        });
        tex_cache.insert(key, idx);
        Some(idx)
    };

    let albedo = surface
        .color_texture
        .as_deref()
        .and_then(|p| load_tex(p, TexRole::Albedo));
    let layer0 = surface.surface_layers.first();
    let normal = layer0
        .and_then(|l| l.normal_roughness.as_deref())
        .and_then(|p| load_tex(p, TexRole::Normal));
    let (ao, ao_channel) = layer0
        .and_then(|l| {
            let p = l.occlusion.as_deref()?;
            let idx = load_tex(p, TexRole::Ao)?;
            let ch = match l.occlusion_channel {
                crate::map_scene::OcclusionChannel::R => 0,
                crate::map_scene::OcclusionChannel::B => 2,
                crate::map_scene::OcclusionChannel::A => 3,
            };
            Some((Some(idx), ch))
        })
        .unwrap_or((None, 0));

    let (alpha_cutout, alpha_cutoff) = match surface.alpha {
        AlphaMode::Cutout { reference } => (true, reference.clamp(0.05, 0.95)),
        _ => (false, 0.5),
    };

    let metalness = read_material_scalar(&data, "g_flMetalness", 0.0).clamp(0.0, 1.0);
    let reflectance = read_material_scalar(&data, "g_flReflectance", 0.04).clamp(0.01, 0.25);

    let mat = NativeActorMaterial {
        albedo,
        normal,
        ao,
        ao_channel,
        alpha_cutout,
        alpha_cutoff,
        two_sided: surface.two_sided,
        metalness,
        reflectance,
        tint: instance_tint,
    };
    Ok((mat, surface.uv_scale, surface.uv_offset))
}

fn read_material_scalar(data: &crate::Kv3Value, name: &str, default: f32) -> f32 {
    data.get("m_floatParams")
        .and_then(|v| v.array().ok())
        .and_then(|arr| {
            arr.iter().find_map(|entry| {
                let n = entry.get("m_name")?.string().ok()?;
                if n == name {
                    #[allow(clippy::cast_possible_truncation)]
                    entry.get("m_flValue")?.float().ok().map(|f| f as f32)
                } else {
                    None
                }
            })
        })
        .unwrap_or(default)
}

fn compute_flat_smooth_normals(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut acc = vec![[0.0f32; 3]; positions.len()];
    for &[a, b, c] in triangles {
        let (Some(pa), Some(pb), Some(pc)) = (
            positions.get(a as usize),
            positions.get(b as usize),
            positions.get(c as usize),
        ) else {
            continue;
        };
        let ab = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let ac = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
        let n = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        for idx in [a as usize, b as usize, c as usize] {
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
    acc
}
