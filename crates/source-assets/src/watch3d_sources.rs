//! Dependency closure, world-pose snapshot, and slim item schema builder for
//! `Watch3D` browser-side first-person and third-person equipment composition.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::{
    Cs2AssetStore, Kv3Value, NativeAnimationKit, NativeBoneTransform, NativeMotion,
    NativePoseClass, NativeSkinnedModel, Resource, Result, SourceAssetError, VpkArchive,
    cosmetics::{ITEMS_GAME_PATH, ItemSchema, decode_catalog_text, item_schema, parse_key_values},
    decode_kv3,
    map_render::model::{Model, Skinning},
};

const NAMETAG: &str = "weapons/models/shared/nametag/nametag_module.vmdl";
const STATTRAK: &str = "weapons/models/shared/stattrak/stattrak_module.vmdl";
const STATTRAK_KNIFE: &str = "weapons/models/shared/stattrak/stattrak_module_knife.vmdl";
const FALLBACK_CT_MODEL: &str = "agents/models/ctm_sas/ctm_sas.vmdl";
const FALLBACK_T_MODEL: &str = "agents/models/tm_phoenix/tm_phoenix.vmdl";

/// Virtual path inside `sources/` for the serialized third-person world pose snapshot.
pub const WORLD_POSE_PATH: &str = "watch3d/world_pose.json";

/// Column-major 4x4 affine matrix (`m[col][row]`).
type Mat4 = [[f32; 4]; 4];

const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Compact snapshot of CS2's standing third-person idle poses and weapon mounts
/// so the browser compositor can pose any agent and held weapon without loading
/// the full animation kit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Watch3dWorldPose {
    /// `idle_rifle` world-space bone matrices keyed by bone name.
    pub bones: BTreeMap<String, Mat4>,
    /// Default `wpn` attachment translation in Source 2 space (`+X` forward, `+Z` up).
    pub hand: [f32; 3],
    /// Default weapon mount matrix per pose class (`rifle`, `pistol`, `knife`, `grenade`, `c4`).
    pub class_mounts: BTreeMap<String, Mat4>,
    /// Per-rig secondary mount overrides keyed by `"<class>:<rig_path>"`.
    pub rig_mounts: BTreeMap<String, Mat4>,
    /// Item definition index -> pose class name.
    pub item_classes: BTreeMap<u16, String>,
}

/// Result of posing a third-person agent or weapon in Source 2 space.
#[derive(Debug, Clone)]
pub struct WorldBakedGeometry {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub dimensions: [f32; 3],
    pub hand: [f32; 3],
}

impl Watch3dWorldPose {
    /// Extracts the compact third-person pose snapshot from a full animation kit.
    pub fn from_kit(kit: &NativeAnimationKit) -> Result<Self> {
        let skel = kit
            .world_skeleton()
            .ok_or_else(|| SourceAssetError::InvalidResource {
                offset: 0,
                message: "missing worldmodel skeleton".to_owned(),
            })?;
        let idle_world = |class: NativePoseClass| {
            let frame = kit
                .class_clip(class, NativeMotion::Idle, None)
                .and_then(|clip| clip.frames.first())
                .map_or(skel.bind.as_slice(), Vec::as_slice);
            compose_world(&skel.parents, frame)
        };
        let rifle_world = idle_world(NativePoseClass::Rifle);
        let mut bones = BTreeMap::new();
        for (idx, name) in skel.names.iter().enumerate() {
            if let Some(&mat) = rifle_world.get(idx) {
                bones.insert(name.clone(), mat);
            }
        }
        let hand = skel
            .bone("wpn")
            .or_else(|| skel.bone("weapon_hand_r"))
            .and_then(|idx| rifle_world.get(idx).copied())
            .map_or([12.0, -5.0, 51.0], translation);

        let mut class_mounts = BTreeMap::new();
        let mut rig_mounts = BTreeMap::new();
        for class in NativePoseClass::ALL {
            let label = class.name();
            let world_bones = idle_world(class);
            let default_mount = skel
                .bone("wpn")
                .or_else(|| skel.bone("weapon_hand_r"))
                .and_then(|idx| world_bones.get(idx).copied())
                .unwrap_or(IDENTITY);
            class_mounts.insert(label.to_owned(), default_mount);
            for (&rig_id, &mount_idx) in &skel.secondary_mounts {
                if let Some(rig_skel) = kit.skeletons.get(rig_id)
                    && let Some(&mat) = world_bones.get(mount_idx)
                {
                    rig_mounts.insert(format!("{label}:{}", rig_skel.path), mat);
                }
            }
        }

        let mut item_classes = BTreeMap::new();
        for entry in &kit.weapons {
            item_classes.insert(entry.item, entry.pose_class.name().to_owned());
        }

        Ok(Self {
            bones,
            hand,
            class_mounts,
            rig_mounts,
            item_classes,
        })
    }

    /// Skins a third-person agent model into standing `idle_rifle` pose, grounds
    /// its feet at `z = 0`, and returns Source 2 geometry + bounds + hand mount.
    pub fn bake_agent(&self, model: &NativeSkinnedModel) -> WorldBakedGeometry {
        let bone_count = model.bones.len();
        let mut model_world = vec![IDENTITY; bone_count];
        for i in 0..bone_count {
            if let Some(&sw) = self.bones.get(&model.bones[i].name) {
                model_world[i] = sw;
            } else {
                let local = motion_to_mat4(model.bones[i].bind);
                model_world[i] = match model.bones[i].parent {
                    Some(p) if p < i => mul_mat4(model_world[p], local),
                    _ => local,
                };
            }
        }
        let palette: Vec<Mat4> = model_world
            .iter()
            .enumerate()
            .map(|(i, &mw)| {
                let inv = model
                    .inverse_binds
                    .get(i)
                    .copied()
                    .map_or(IDENTITY, rows3x4_to_mat4);
                mul_mat4(mw, inv)
            })
            .collect();

        let mut positions = Vec::with_capacity(model.positions.len());
        let mut normals = Vec::with_capacity(model.normals.len());
        let mut min_z = f32::INFINITY;

        for i in 0..model.positions.len() {
            let pos = model.positions[i];
            let norm = model.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
            let (sp, sn) = if let (Some(&j), Some(&w)) = (model.joints.get(i), model.weights.get(i))
            {
                let sum: f32 = w.iter().map(|&b| f32::from(b)).sum();
                if sum > 0.0 && !palette.is_empty() {
                    let mut blended = [[0.0_f32; 4]; 4];
                    for lane in 0..4 {
                        let weight = f32::from(w[lane]) / sum;
                        if weight == 0.0 {
                            continue;
                        }
                        let mat = palette
                            .get(usize::from(j[lane]))
                            .copied()
                            .unwrap_or(IDENTITY);
                        for col in 0..4 {
                            for row in 0..4 {
                                blended[col][row] += mat[col][row] * weight;
                            }
                        }
                    }
                    (
                        transform_point(blended, pos),
                        transform_normal(blended, norm),
                    )
                } else {
                    (pos, norm)
                }
            } else {
                (pos, norm)
            };
            if sp[2].is_finite() {
                min_z = min_z.min(sp[2]);
            }
            positions.push(sp);
            normals.push(sn);
        }

        let z_shift = if min_z.is_finite() { min_z } else { 0.0 };
        for p in &mut positions {
            p[2] -= z_shift;
        }
        let (min, max, dimensions) = bounds_of(&positions);
        let hand = [self.hand[0], self.hand[1], self.hand[2] - z_shift];
        WorldBakedGeometry {
            positions,
            normals,
            min,
            max,
            dimensions,
            hand,
        }
    }

    /// Transforms a third-person weapon into held Source 2 pose (`mount * attach_inv_bind`).
    pub fn bake_weapon(&self, model: &NativeSkinnedModel, item: u16) -> WorldBakedGeometry {
        let class = self.item_classes.get(&item).map_or("rifle", String::as_str);
        let mount = model
            .rig
            .as_deref()
            .and_then(|rig| self.rig_mounts.get(&format!("{class}:{rig}")).copied())
            .or_else(|| self.class_mounts.get(class).copied())
            .unwrap_or(IDENTITY);
        let hand = translation(mount);
        let attach_inv = rows3x4_to_mat4(model.attach_inv_bind);
        let xform = mul_mat4(mount, attach_inv);

        let positions: Vec<[f32; 3]> = model
            .positions
            .iter()
            .map(|&p| transform_point(xform, p))
            .collect();
        let normals: Vec<[f32; 3]> = (0..model.positions.len())
            .map(|i| {
                let n = model.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
                transform_normal(xform, n)
            })
            .collect();
        let (min, max, dimensions) = bounds_of(&positions);
        WorldBakedGeometry {
            positions,
            normals,
            min,
            max,
            dimensions,
            hand,
        }
    }
}

fn bounds_of(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in positions {
        for axis in 0..3 {
            if p[axis].is_finite() {
                min[axis] = min[axis].min(p[axis]);
                max[axis] = max[axis].max(p[axis]);
            }
        }
    }
    if !min[0].is_finite() {
        return ([0.0; 3], [0.0; 3], [1.0; 3]);
    }
    let dims = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    (min, max, dims)
}

fn rows3x4_to_mat4(rows: [[f32; 4]; 3]) -> Mat4 {
    [
        [rows[0][0], rows[1][0], rows[2][0], 0.0],
        [rows[0][1], rows[1][1], rows[2][1], 0.0],
        [rows[0][2], rows[1][2], rows[2][2], 0.0],
        [rows[0][3], rows[1][3], rows[2][3], 1.0],
    ]
}

fn motion_to_mat4(transform: NativeBoneTransform) -> Mat4 {
    let [qx, qy, qz, qw] = transform.rotation;
    let len = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
    let (x, y, z, w) = if len > 1e-6 {
        (qx / len, qy / len, qz / len, qw / len)
    } else {
        (0.0, 0.0, 0.0, 1.0)
    };
    let scale = transform.scale;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;

    [
        [
            (1.0 - 2.0 * (yy + zz)) * scale,
            (2.0 * (xy + wz)) * scale,
            (2.0 * (xz - wy)) * scale,
            0.0,
        ],
        [
            (2.0 * (xy - wz)) * scale,
            (1.0 - 2.0 * (xx + zz)) * scale,
            (2.0 * (yz + wx)) * scale,
            0.0,
        ],
        [
            (2.0 * (xz + wy)) * scale,
            (2.0 * (yz - wx)) * scale,
            (1.0 - 2.0 * (xx + yy)) * scale,
            0.0,
        ],
        [
            transform.translation[0],
            transform.translation[1],
            transform.translation[2],
            1.0,
        ],
    ]
}

fn mul_mat4(a: Mat4, b: Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = a[0][row] * b[col][0]
                + a[1][row] * b[col][1]
                + a[2][row] * b[col][2]
                + a[3][row] * b[col][3];
        }
    }
    out
}

fn transform_point(m: Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

fn transform_normal(mat: Mat4, normal: [f32; 3]) -> [f32; 3] {
    let x = mat[0][0] * normal[0] + mat[1][0] * normal[1] + mat[2][0] * normal[2];
    let y = mat[0][1] * normal[0] + mat[1][1] * normal[1] + mat[2][1] * normal[2];
    let z = mat[0][2] * normal[0] + mat[1][2] * normal[1] + mat[2][2] * normal[2];
    let len = (x * x + y * y + z * z).sqrt();
    if len > 1e-6 && len.is_finite() {
        [x / len, y / len, z / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn translation(m: Mat4) -> [f32; 3] {
    [m[3][0], m[3][1], m[3][2]]
}

fn compose_world(parents: &[Option<usize>], local: &[NativeBoneTransform]) -> Vec<Mat4> {
    let mut world = vec![IDENTITY; parents.len()];
    for i in 0..parents.len() {
        let m = local.get(i).copied().map_or(IDENTITY, motion_to_mat4);
        world[i] = match parents[i] {
            Some(p) if p < i => mul_mat4(world[p], m),
            _ => m,
        };
    }
    world
}

/// Whether a `.vtex_c` texture carries colour artwork (eligible for WebP) or
/// linear/encoded data (must stay lossless BCn/Zstd).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watch3dTextureUsage {
    Color,
    Data,
}

/// Target extraction policy for one VPK file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watch3dSourceTarget {
    /// Non-texture resource (`.vmdl_c`, `.vmat_c`, `.vcompmat_c`), eligible for Zstd.
    Binary,
    /// Compiled texture `.vtex_c` with its max dimension cap and usage class.
    Texture {
        max_edge: u32,
        usage: Watch3dTextureUsage,
    },
}

/// Summary counts from walking CS2's first- and third-person cosmetic dependency graph.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Watch3dSourceStats {
    pub weapons: usize,
    pub agents: usize,
    pub gloves: usize,
    pub paint_kits: usize,
    pub stickers: usize,
    pub charms: usize,
    pub missing_entries: Vec<String>,
}

/// Complete set of VPK virtual paths needed by the `Watch3D` WASM compositor.
#[derive(Debug)]
pub struct Watch3dSourcePlan {
    /// Slimmed `scripts/items/items_game.txt` that parses to the identical `ItemSchema`.
    pub slim_items_game: Vec<u8>,
    /// Compact JSON snapshot of third-person standing pose and weapon mounts.
    pub world_pose_json: Vec<u8>,
    /// Virtual path -> extraction target.
    pub files: BTreeMap<String, Watch3dSourceTarget>,
    pub stats: Watch3dSourceStats,
}

impl Cs2AssetStore {
    /// Walks all CS2 first-person AND third-person weapons, paint kits, agents,
    /// gloves, stickers, and charms from `pak01_dir.vpk`.
    pub fn collect_watch3d_sources(
        &self,
        weapon_edge: u32,
        agent_edge: u32,
        sticker_edge: u32,
    ) -> Result<Watch3dSourcePlan> {
        let package = self
            .package()
            .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".to_owned()))?;
        let orig_items_bytes = package.read(ITEMS_GAME_PATH)?;
        let orig_kv = parse_key_values(&decode_catalog_text(&orig_items_bytes)?)?;
        let schema = item_schema(&orig_kv)?;
        let slim_items_game = build_slim_items_game(&schema)?;

        let kit = self.load_native_animation_kit()?;
        let world_pose = Watch3dWorldPose::from_kit(&kit)?;
        let world_pose_json =
            serde_json::to_vec(&world_pose).map_err(|error| SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("serialize world_pose: {error}"),
            })?;

        let mut collector = Collector {
            package: &package,
            files: BTreeMap::new(),
            visited_docs: HashMap::new(),
            queue: VecDeque::new(),
            missing: BTreeSet::new(),
        };
        let mut stats = Watch3dSourceStats::default();

        // 1. Weapons (HD + legacy bodies + material group overrides)
        let mut weapon_models = BTreeSet::new();
        for item in schema.items.values() {
            if let Some(model) = item.model_player.as_deref()
                && model.starts_with("weapons/models/")
            {
                weapon_models.insert(model.to_owned());
            }
        }
        stats.weapons = weapon_models.len();
        for model_path in &weapon_models {
            collector.visit_weapon_model(model_path, weapon_edge)?;
        }

        // Standard weapon accessories (StatTrak / NameTag)
        for accessory in [NAMETAG, STATTRAK, STATTRAK_KNIFE] {
            collector.visit_shown_model(accessory, weapon_edge)?;
        }

        // 2. Agents (BOTH first-person arms AND third-person bodies!) & Gloves
        let mut agent_models =
            BTreeSet::from([FALLBACK_CT_MODEL.to_owned(), FALLBACK_T_MODEL.to_owned()]);
        let mut glove_models = BTreeSet::new();
        for item in schema.items.values() {
            if let Some(model) = item.model_player.as_deref()
                && model.starts_with("agents/models/")
            {
                if model.starts_with("agents/models/shared/arms/") {
                    glove_models.insert(model.to_owned());
                } else {
                    agent_models.insert(model.to_owned());
                }
            }
        }
        stats.agents = agent_models.len();
        stats.gloves = glove_models.len();
        for model_path in &agent_models {
            collector.visit_agent_model(model_path, weapon_edge, agent_edge)?;
        }
        for model_path in &glove_models {
            collector.visit_glove_model(model_path, weapon_edge)?;
        }

        // 3. Paint kits (weapon and glove composite materials)
        for kit_def in schema.paint_kits.values() {
            if let Some(path) = kit_def.composite_material_path.as_deref() {
                if collector.enqueue_doc_if_present(path, weapon_edge)? {
                    stats.paint_kits += 1;
                }
            } else {
                let mut found = false;
                for candidate in [
                    format!("weapons/paints/legacy/{}.vcompmat", kit_def.name),
                    format!("gloves/paints/{}.vcompmat", kit_def.name),
                ] {
                    if collector.enqueue_doc_if_present(&candidate, weapon_edge)? {
                        found = true;
                    }
                }
                if found {
                    stats.paint_kits += 1;
                }
            }
        }

        // 4. Stickers
        for path in schema.stickers.values() {
            let candidate = format!("stickers/{path}.vmat");
            if collector.enqueue_doc_if_present(&candidate, sticker_edge)? {
                stats.stickers += 1;
            }
        }

        // 5. Charms (keychains)
        let mut charm_models = BTreeSet::new();
        for path in schema.charms.values() {
            charm_models.insert(path.clone());
        }
        for model_path in &charm_models {
            if collector.visit_shown_model(model_path, weapon_edge)? {
                stats.charms += 1;
            }
        }

        // Drain all queued `.vmat_c` and `.vcompmat_c` dependencies recursively.
        collector.drain_queue()?;
        stats.missing_entries = collector.missing.into_iter().collect();

        Ok(Watch3dSourcePlan {
            slim_items_game,
            world_pose_json,
            files: collector.files,
            stats,
        })
    }
}

struct Collector<'a> {
    package: &'a VpkArchive,
    files: BTreeMap<String, Watch3dSourceTarget>,
    visited_docs: HashMap<String, u32>,
    queue: VecDeque<(String, u32)>,
    missing: BTreeSet<String>,
}

impl Collector<'_> {
    fn record_binary(&mut self, compiled_path: String) {
        self.files
            .entry(compiled_path)
            .or_insert(Watch3dSourceTarget::Binary);
    }

    fn record_texture(&mut self, compiled_path: String, max_edge: u32, usage: Watch3dTextureUsage) {
        // Belt-and-suspenders: never WebP-compress a texture whose path names a data map.
        let usage = if looks_like_data_texture(&compiled_path) {
            Watch3dTextureUsage::Data
        } else {
            usage
        };
        self.files
            .entry(compiled_path)
            .and_modify(|existing| {
                if let Watch3dSourceTarget::Texture {
                    max_edge: prev_edge,
                    usage: prev_usage,
                } = existing
                {
                    *prev_edge = (*prev_edge).max(max_edge);
                    if usage == Watch3dTextureUsage::Data {
                        *prev_usage = Watch3dTextureUsage::Data;
                    }
                }
            })
            .or_insert(Watch3dSourceTarget::Texture { max_edge, usage });
    }

    fn enqueue_doc_if_present(&mut self, path: &str, max_edge: u32) -> Result<bool> {
        let Some(compiled) = normalize_compiled(path) else {
            return Ok(false);
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(false);
        }
        self.record_binary(compiled.clone());
        let needs_visit = self
            .visited_docs
            .get(&compiled)
            .is_none_or(|&prev| max_edge > prev);
        if needs_visit {
            self.visited_docs.insert(compiled.clone(), max_edge);
            self.queue.push_back((compiled, max_edge));
        }
        Ok(true)
    }

    fn enqueue_doc_or_missing(&mut self, path: &str, max_edge: u32) -> Result<()> {
        if !self.enqueue_doc_if_present(path, max_edge)?
            && let Some(compiled) = normalize_compiled(path)
        {
            self.missing.insert(compiled);
        }
        Ok(())
    }

    fn visit_weapon_model(&mut self, model_path: &str, edge: u32) -> Result<()> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(());
        };
        if self.package.entry(&compiled)?.is_none() {
            self.missing.insert(compiled);
            return Ok(());
        }
        self.record_binary(compiled.clone());
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let old = mesh_group_mask(&model, "body_legacy");
        let new = mesh_group_mask(&model, "body_hd");
        let bodies = old | new;
        let mut materials = BTreeSet::new();
        for mesh in &model.meshes {
            let include = if bodies == 0 {
                mesh.shown
            } else {
                mesh.groups.is_some_and(|groups| groups & bodies != 0)
            };
            if include {
                for draw in &mesh.draws {
                    materials.insert(draw.material.clone());
                }
            }
        }
        for (_, group_materials) in &model.material_groups {
            for material in group_materials {
                materials.insert(material.clone());
            }
        }
        for material in materials {
            self.enqueue_doc_or_missing(&material, edge)?;
        }
        Ok(())
    }

    fn visit_agent_model(&mut self, model_path: &str, fp_edge: u32, tp_edge: u32) -> Result<()> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(());
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(());
        }
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let fp_mask = mesh_group_mask(&model, "firstperson_default")
            | mesh_group_mask(&model, "firstperson_hide_default_gloves");
        let tp_mask = mesh_group_mask(&model, "thirdperson_default")
            | mesh_group_mask(&model, "thirdperson_hide_default_gloves");
        if fp_mask == 0 && tp_mask == 0 {
            return Ok(());
        }
        self.record_binary(compiled);
        let mut fp_materials = BTreeSet::new();
        let mut tp_materials = BTreeSet::new();
        for mesh in &model.meshes {
            let first_person = mesh.groups.is_some_and(|groups| groups & fp_mask != 0);
            let third_person = if tp_mask != 0 {
                mesh.groups.is_some_and(|groups| groups & tp_mask != 0)
            } else {
                mesh.shown && !first_person
            };
            if first_person {
                for draw in &mesh.draws {
                    fp_materials.insert(draw.material.clone());
                }
            } else if third_person {
                for draw in &mesh.draws {
                    tp_materials.insert(draw.material.clone());
                }
            }
        }
        for material in fp_materials {
            self.enqueue_doc_or_missing(&material, fp_edge)?;
        }
        for material in tp_materials {
            self.enqueue_doc_or_missing(&material, tp_edge)?;
        }
        Ok(())
    }

    fn visit_glove_model(&mut self, model_path: &str, edge: u32) -> Result<()> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(());
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(());
        }
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let mask = mesh_group_mask(&model, "firstperson_default")
            | mesh_group_mask(&model, "thirdperson_default");
        self.record_binary(compiled);
        let mut materials = BTreeSet::new();
        for mesh in &model.meshes {
            let include = if mask != 0 {
                mesh.groups.is_some_and(|groups| groups & mask != 0) || mesh.shown
            } else {
                mesh.shown
            };
            if include {
                for draw in &mesh.draws {
                    materials.insert(draw.material.clone());
                }
            }
        }
        for material in materials {
            self.enqueue_doc_or_missing(&material, edge)?;
        }
        Ok(())
    }

    fn visit_shown_model(&mut self, model_path: &str, edge: u32) -> Result<bool> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(false);
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(false);
        }
        self.record_binary(compiled.clone());
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let mut materials = BTreeSet::new();
        for mesh in model.meshes.iter().filter(|mesh| mesh.shown) {
            for draw in &mesh.draws {
                materials.insert(draw.material.clone());
            }
        }
        for material in materials {
            self.enqueue_doc_or_missing(&material, edge)?;
        }
        Ok(true)
    }

    fn drain_queue(&mut self) -> Result<()> {
        while let Some((doc_path, edge)) = self.queue.pop_front() {
            let bytes = self.package.read(&doc_path)?;
            let resource = Resource::parse(&bytes)?;
            let Some(data_block) = resource.unique(*b"DATA")? else {
                continue;
            };
            let Ok(kv3) = decode_kv3(data_block.data) else {
                continue;
            };
            let mut refs = Vec::new();
            collect_kv3_refs(&kv3, None, &mut refs);
            for (reference, usage) in refs {
                let Some(compiled) = normalize_compiled(&reference) else {
                    continue;
                };
                if has_ext(&compiled, &["vtex_c"]) {
                    if self.package.entry(&compiled)?.is_some() {
                        self.record_texture(compiled, edge, usage);
                    } else {
                        self.missing.insert(compiled);
                    }
                } else if has_ext(&compiled, &["vmat_c", "vcompmat_c"]) {
                    self.enqueue_doc_if_present(&compiled, edge)?;
                }
            }
        }
        Ok(())
    }
}

fn is_color_param(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "g_tsticker0"
            | "g_tcolor"
            | "g_tpattern"
            | "g_toverlay"
            | "g_tgrunge"
            | "g_tgrunge1"
            | "g_tgrunge2"
            | "g_tgrunge3"
            | "g_tgrunge4"
            | "g_teyealbedo1"
            | "g_tsharedcoloroverlay"
            | "g_tsurface1"
            | "g_tsurface2"
            | "g_tsurface3"
            | "g_tsurface4"
            | "g_tsubstrate1"
            | "g_tsubstrate2"
            | "g_tsubstrate3"
            | "g_tsubstrate4"
            | "pattern"
            | "overlay"
            | "albedo"
            | "color"
            | "grunge"
    ) {
        return true;
    }
    // `.vcompmat` loose texture variables (e.g. `pattern_texture`, `albedo_texture`,
    // `overlay_texture`, `grunge_texture`) exclude any mask/data suffixes.
    let is_visual = lower.contains("pattern")
        || lower.contains("albedo")
        || lower.contains("overlay")
        || lower.contains("grunge");
    let is_data = lower.contains("mask")
        || lower.contains("normal")
        || lower.contains("rough")
        || lower.contains("metal")
        || lower.contains("wear")
        || lower.contains("ao")
        || lower.contains("pos");
    is_visual && !is_data
}

fn looks_like_data_texture(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    for needle in [
        "normal",
        "metal",
        "rough",
        "mask",
        "_ao",
        "ao_",
        "_pos",
        "pos_",
        "position",
        "wear",
        "tint_id",
        "tintid",
        "layer_id",
        "layerid",
        "layermask",
        "cavity",
        "sss",
        "ramp",
        "noise",
        "glitter",
        "spectrum",
        "scratch",
        "aniso",
        "properties",
        "damage",
        "detail",
        "translucen",
        "falloff",
        "illum",
        "refract",
    ] {
        if lower.contains(needle) {
            return true;
        }
    }
    false
}

fn mesh_group_mask(model: &Model, name: &str) -> u64 {
    model
        .mesh_groups
        .iter()
        .take(64)
        .position(|group| {
            group
                .rsplit_once("#&")
                .map_or(group.as_str(), |(_, label)| label)
                == name
        })
        .map_or(0, |index| 1 << index)
}

fn has_ext(path: &str, exts: &[&str]) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            exts.iter()
                .any(|candidate| ext.eq_ignore_ascii_case(candidate))
        })
}

fn normalize_compiled(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.trim_start_matches("./").trim_start_matches('/');
    if trimmed.is_empty() || trimmed.len() > 1000 || !trimmed.is_ascii() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    if has_ext(&lower, &["vmdl_c", "vmat_c", "vcompmat_c", "vtex_c"]) {
        Some(lower)
    } else if has_ext(&lower, &["vmdl", "vmat", "vcompmat", "vtex"]) {
        Some(format!("{lower}_c"))
    } else {
        None
    }
}

fn collect_kv3_refs(
    value: &Kv3Value,
    param_name: Option<&str>,
    out: &mut Vec<(String, Watch3dTextureUsage)>,
) {
    match value {
        Kv3Value::String(text) => {
            if has_ext(
                text.trim(),
                &["vtex", "vtex_c", "vmat", "vmat_c", "vcompmat", "vcompmat_c"],
            ) {
                let usage = if param_name.is_some_and(is_color_param) {
                    Watch3dTextureUsage::Color
                } else {
                    Watch3dTextureUsage::Data
                };
                out.push((text.clone(), usage));
            }
        }
        Kv3Value::Array(items) => {
            for item in items {
                collect_kv3_refs(item, param_name, out);
            }
        }
        Kv3Value::Object(entries) => {
            // In compiled VMAT `m_textureParams` items and `.vcompmat` loose
            // variables, the sibling `m_name` / `m_strName` names the slot.
            let local_name = entries
                .get("m_name")
                .or_else(|| entries.get("m_strName"))
                .and_then(|v| v.string().ok())
                .or(param_name);
            for entry in entries.values() {
                collect_kv3_refs(entry, local_name, out);
            }
        }
        _ => {}
    }
}

fn kv_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn build_slim_items_game(schema: &ItemSchema) -> Result<Vec<u8>> {
    let mut out = String::with_capacity(512 * 1024);
    out.push_str("\"items_game\"\n{\n\"prefabs\"\n{\n}\n\"items\"\n{\n");
    for (id, item) in &schema.items {
        let _ = writeln!(out, "\"{id}\"\n{{");
        let _ = writeln!(out, "\"name\" \"{}\"", kv_escape(&item.name));
        if let Some(model) = &item.model_player {
            let _ = writeln!(out, "\"model_player\" \"{}\"", kv_escape(model));
        }
        if let Some(ext) = &item.animation_extension {
            let _ = writeln!(
                out,
                "\"visuals\"\n{{\n\"player_animation_extension\" \"{}\"\n}}",
                kv_escape(ext)
            );
        }
        out.push_str("}\n");
    }
    out.push_str("}\n\"paint_kits\"\n{\n");
    for (id, kit) in &schema.paint_kits {
        let _ = writeln!(out, "\"{id}\"\n{{");
        let _ = writeln!(out, "\"name\" \"{}\"", kv_escape(&kit.name));
        if kit.use_legacy_model {
            out.push_str("\"use_legacy_model\" \"1\"\n");
        }
        if let Some(path) = &kit.composite_material_path {
            let _ = writeln!(out, "\"composite_material_path\" \"{}\"", kv_escape(path));
        }
        let _ = writeln!(out, "\"wear_remap_min\" \"{}\"", kit.wear_remap_min);
        let _ = writeln!(out, "\"wear_remap_max\" \"{}\"", kit.wear_remap_max);
        out.push_str("}\n");
    }
    out.push_str("}\n\"sticker_kits\"\n{\n");
    for (id, material) in &schema.stickers {
        let _ = writeln!(
            out,
            "\"{id}\"\n{{\n\"sticker_material\" \"{}\"\n}}",
            kv_escape(material)
        );
    }
    out.push_str("}\n\"keychain_definitions\"\n{\n");
    for (id, model) in &schema.charms {
        let _ = writeln!(
            out,
            "\"{id}\"\n{{\n\"pedestal_display_model\" \"{}\"\n}}",
            kv_escape(model)
        );
    }
    out.push_str("}\n}\n");

    let reparsed = item_schema(&parse_key_values(&out)?)?;
    if reparsed != *schema {
        return Err(SourceAssetError::InvalidResource {
            offset: 0,
            message: "slim items_game round-trip mismatch".to_owned(),
        });
    }
    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cosmetics::{SchemaItem, SchemaPaintKit};

    #[test]
    fn slim_items_game_round_trips_identically() {
        let mut schema = ItemSchema::default();
        schema.items.insert(
            7,
            SchemaItem {
                name: "weapon_ak47".to_owned(),
                model_player: Some("weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned()),
                animation_extension: Some("ak".to_owned()),
            },
        );
        schema.paint_kits.insert(
            0,
            SchemaPaintKit {
                name: "default".to_owned(),
                use_legacy_model: false,
                composite_material_path: None,
                wear_remap_min: 0.06,
                wear_remap_max: 0.8,
            },
        );
        schema.paint_kits.insert(
            282,
            SchemaPaintKit {
                name: "cu_ak47_cobra".to_owned(),
                use_legacy_model: true,
                composite_material_path: Some(
                    "weapons/paints/legacy/cu_ak47_cobra.vcompmat".to_owned(),
                ),
                wear_remap_min: 0.1,
                wear_remap_max: 0.7,
            },
        );
        schema
            .stickers
            .insert(60, "katowice2014/ibuypower_holo".to_owned());
        schema.charms.insert(
            37,
            "weapons/keychains/kc_missinglink/kc_missinglink.vmdl".to_owned(),
        );

        let bytes = build_slim_items_game(&schema).unwrap();
        let reparsed =
            item_schema(&parse_key_values(std::str::from_utf8(&bytes).unwrap()).unwrap()).unwrap();
        assert_eq!(reparsed, schema);
    }

    #[test]
    fn classifies_color_vs_data_textures_conservatively() {
        assert!(!looks_like_data_texture(
            "stickers/katowice2014/ibuypower_holo_psd_1234.vtex_c"
        ));
        assert!(looks_like_data_texture(
            "items/assets/paintkits/ht_poly_camo_pattern_mask_psd_1476acbd.vtex_c"
        ));
        assert!(looks_like_data_texture(
            "weapons/models/ak47/materials/ak47_normal_psd_abcd.vtex_c"
        ));
        assert!(looks_like_data_texture(
            "characters/models/shared/arms/glove_sporty/glove_layermask_psd_01.vtex_c"
        ));
    }
}
