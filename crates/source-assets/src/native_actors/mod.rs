//! Direct in-memory CS2 agent, glove, weapon skin, sticker, accessory,
//! first-person viewmodel, and full Animgraph2 animation kit loader for `vibe-cs-renderer`.
//!
//! Reads agents (`m_nPawnCharacterDefIndex`), custom gloves with 4-layer `.vcompmat`
//! textile/wear baking, weapons with `.vcompmat` paint kit recipes, 5-slot UV2 stickers
//! (including holo/glitter/foil finishes), physical StatTrak/NameTag/Charm sub-meshes,
//! MDAT attachments, and full Animgraph2 skeletons/clips directly from `pak01_dir.vpk`
//! into Rust structs with zero intermediate `.vskm`/`.vpkt` container serialization.

mod decorations;
mod items;
mod kit;
mod nm;
mod skinned;
mod skins;
mod stickers;
#[cfg(test)]
mod tests;
mod types;

use std::collections::HashMap;

use rayon::prelude::*;

pub use types::{
    NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeActorPack, NativeAnimationKit,
    NativeBoneTransform, NativeClassClip, NativeClipEvent, NativeDirection, NativeEyeballParams,
    NativeIronsightOpacity, NativeKitSkeleton, NativeModelAttachment, NativeModelRole,
    NativeMotion, NativePoseClass, NativePoseClip, NativePoseTrack, NativeSkinScattering,
    NativeSkinnedModel, NativeWeaponDelta, NativeWeaponEntry, NativeWeaponLabel,
    NativeWeaponReload,
};

use skinned::{Colour, assemble, assemble_parts, inverse_bind_world_rows};
use skins::{PaintBake, PaintKit, bake_glove_paint, bake_paint};

use crate::{
    Cs2AssetStore, Resource, Result, SourceAssetError, VpkArchive, decode_kv3,
    map_render::model::{Mesh, Model, Skinning},
    read_compiled_resource,
};

const DEFAULT_CT_AGENT_ID: u16 = 5037; // ctm_sas
const DEFAULT_T_AGENT_ID: u16 = 5036; // tm_phoenix
const FALLBACK_CT_MODEL: &str = "agents/models/ctm_sas/ctm_sas.vmdl";
const FALLBACK_T_MODEL: &str = "agents/models/tm_phoenix/tm_phoenix.vmdl";

const AGENT_EDGE: u32 = 512;
const WEAPON_EDGE: u32 = 256;
const VIEWMODEL_EDGE: u32 = 1024;
const WEAPON_FINISH_EDGE: u32 = 2048;
const LEGACY_BODY: &str = "body_legacy";
const HD_BODY: &str = "body_hd";
const WEAPON_ROOT: &str = "weapon";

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

pub(super) fn kit_invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: format!("animation kit: {}", message.into()),
    }
}

pub(super) fn model_invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: format!("actor model: {}", message.into()),
    }
}

/// The game package and item schema backing an in-memory build.
pub(super) struct Source<'a> {
    store: &'a Cs2AssetStore,
    package: &'a VpkArchive,
}

impl Source<'_> {
    /// A compiled resource by its source name, such as `a/b.vmdl`.
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        read_compiled_resource(&[self.package], name)
    }

    fn schema(&self) -> Result<std::sync::Arc<crate::cosmetics::ItemSchema>> {
        self.store.item_schema()
    }
}

pub(super) fn with_source<T>(
    store: &Cs2AssetStore,
    build: impl FnOnce(&Source) -> Result<T>,
) -> Result<T> {
    let package = store
        .package()
        .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".to_owned()))?;
    build(&Source {
        store,
        package: &package,
    })
}

impl Cs2AssetStore {
    /// Loads the complete in-memory Animgraph2 animation kit (`worldmodel.vnmskel`,
    /// `viewmodel.vnmskel`, weapon rigs, all 3 pose classes with 8-direction gaits,
    /// stances, and actions with planted-foot stride calibration, per-weapon additive
    /// deltas, world and viewmodel action clips with clip events, and the weapon table).
    pub fn load_native_animation_kit(&self) -> Result<NativeAnimationKit> {
        with_source(self, kit::build)
    }

    /// Loads any CS2 agent (`m_nPawnCharacterDefIndex`) directly into memory, supporting
    /// `mesh_group_mask`, custom gloves with 4-layer `.vcompmat` paint/wear baking, and
    /// 1024px first-person viewmodel arms (`firstperson_default` / `firstperson_hide_default_gloves`).
    pub fn load_native_agent(
        &self,
        character_def: u16,
        mesh_group_mask: Option<u64>,
        glove: Option<(u16, u32, u32, f32)>,
        first_person: bool,
    ) -> Result<NativeSkinnedModel> {
        with_source(self, |source| {
            let role = if first_person {
                NativeModelRole::FirstPerson
            } else {
                NativeModelRole::ThirdPerson
            };
            load_agent_from_source(source, character_def, None, mesh_group_mask, glove, role)
        })
    }

    /// Loads any CS2 weapon directly into memory with full `.vcompmat` paint kit baking,
    /// `PaintRandom` pattern seed and wear, automatic `body_legacy`/`body_hd` selection,
    /// 5-slot UV2 sticker projection (including holo/glitter/foil finish masks), physical
    /// StatTrak/NameTag/Charm sub-meshes, MDAT attachments, and 2048px first-person quality.
    #[allow(
        clippy::too_many_arguments,
        reason = "weapon item, skin, stickers, accessories, and view role"
    )]
    pub fn load_native_weapon(
        &self,
        item_def: u16,
        paint: Option<(u32, u32, f32)>,
        stickers: [Option<[u32; 7]>; 5],
        stattrak: bool,
        nametag: bool,
        charm: Option<(u32, Option<[f32; 3]>)>,
        first_person: bool,
    ) -> Result<NativeSkinnedModel> {
        with_source(self, |source| {
            let role = if first_person {
                NativeModelRole::FirstPerson
            } else {
                NativeModelRole::ThirdPerson
            };
            load_weapon_from_source(
                source,
                item_def,
                paint,
                stickers,
                stattrak,
                nametag,
                charm,
                role,
            )
        })
    }

    /// Loads default CS2 CT/T agent models, competitive 3D weapon models, and the full
    /// Animgraph2 animation kit directly from local `pak01_dir.vpk` into memory for
    /// `vibe-cs-renderer`.
    pub fn load_native_actor_pack(&self) -> Result<NativeActorPack> {
        with_source(self, |source| {
            let schema = source.schema()?;

            // 1. Load full Animgraph2 animation kit (worldmodel + viewmodel + weapon rigs + clips).
            let kit = kit::build(source)?;
            let world_skel = kit
                .world_skeleton()
                .ok_or_else(|| kit_invalid("missing worldmodel skeleton"))?;
            let skeleton_names = world_skel.names.clone();
            let skeleton_parents = world_skel.parents.clone();
            let skeleton_bind = world_skel.bind.clone();

            // Populate legacy `clips` map for existing renderer code (including compatibility aliases).
            let mut clips = HashMap::with_capacity(kit.class_clips.len() + 4);
            for clip in &kit.class_clips {
                let pose_clip = NativePoseClip {
                    duration: clip.duration.max(0.01),
                    frames: clip.frames.clone(),
                };
                match (clip.class, clip.motion, clip.direction) {
                    (NativePoseClass::Rifle, NativeMotion::Run, Some(NativeDirection::N)) => {
                        clips.insert("run_rifle".to_owned(), pose_clip.clone());
                    }
                    (NativePoseClass::Pistol, NativeMotion::Run, Some(NativeDirection::N)) => {
                        clips.insert("run_pistol".to_owned(), pose_clip.clone());
                    }
                    (NativePoseClass::Knife, NativeMotion::Run, Some(NativeDirection::N)) => {
                        clips.insert("run_knife".to_owned(), pose_clip.clone());
                    }
                    (_, NativeMotion::Death, None) => {
                        clips
                            .entry("death".to_owned())
                            .or_insert_with(|| pose_clip.clone());
                    }
                    _ => {}
                }
                clips.insert(clip.name.clone(), pose_clip);
            }

            // 2. Load default CT & T third-person agent models in parallel.
            let (ct_res, t_res) = rayon::join(
                || {
                    load_agent_from_source(
                        source,
                        DEFAULT_CT_AGENT_ID,
                        Some(FALLBACK_CT_MODEL),
                        None,
                        None,
                        NativeModelRole::ThirdPerson,
                    )
                },
                || {
                    load_agent_from_source(
                        source,
                        DEFAULT_T_AGENT_ID,
                        Some(FALLBACK_T_MODEL),
                        None,
                        None,
                        NativeModelRole::ThirdPerson,
                    )
                },
            );
            let ct_agent = ct_res?;
            let t_agent = t_res?;

            // 3. Load standard CS2 third-person world weapons in parallel (skipping any missing).
            let weapon_targets: Vec<(&str, u16)> = STANDARD_WEAPONS
                .iter()
                .filter_map(|&name| {
                    let (&id, _) = schema.items.iter().find(|(_, item)| {
                        item.name == name
                            && item
                                .model_player
                                .as_deref()
                                .is_some_and(|p| p.starts_with("weapons/models/"))
                    })?;
                    Some((name, id))
                })
                .collect();
            let weapons: HashMap<String, NativeSkinnedModel> = weapon_targets
                .par_iter()
                .filter_map(|&(name, item_def)| {
                    let model = load_weapon_from_source(
                        source,
                        item_def,
                        None,
                        [None; 5],
                        false,
                        false,
                        None,
                        NativeModelRole::ThirdPerson,
                    )
                    .ok()?;
                    Some((name.to_owned(), model))
                })
                .collect();

            Ok(NativeActorPack {
                skeleton_names,
                skeleton_parents,
                skeleton_bind,
                clips,
                kit,
                ct_agent,
                t_agent,
                weapons,
            })
        })
    }
}

fn load_agent_from_source(
    source: &Source,
    character: u16,
    fallback_path: Option<&str>,
    mesh_group_mask: Option<u64>,
    glove: Option<(u16, u32, u32, f32)>,
    role: NativeModelRole,
) -> Result<NativeSkinnedModel> {
    let schema = source.schema()?;
    let model_path = schema
        .items
        .get(&character)
        .and_then(|item| item.model_player.as_deref())
        .filter(|model| model.starts_with("agents/models/"))
        .or(fallback_path)
        .ok_or_else(|| model_invalid(format!("item {character} is not an agent")))?;
    let model_bytes = source.read(model_path)?;
    let model = parse_model_bytes(&model_bytes, model_path)?;
    let glove_item = glove.and_then(|(item, ..)| {
        schema
            .items
            .get(&item)?
            .model_player
            .as_deref()
            .filter(|path| path.starts_with("agents/models/shared/arms/"))
    });
    let glove_model = glove_item
        .map(|path| read_model(source, path))
        .transpose()?;
    let first_person = role == NativeModelRole::FirstPerson;
    let groups = if first_person {
        let group = if glove_model.is_some() {
            "firstperson_hide_default_gloves"
        } else {
            "firstperson_default"
        };
        Some(require_group(&model, group)?)
    } else {
        agent_groups(&model, mesh_group_mask, glove_model.is_some())
    };
    let meshes = group_meshes(&model, groups);
    let paint = glove.and_then(|(_, kit, seed, wear)| {
        Some((schema.paint_kits.get(&kit)?.name.as_str(), seed, wear))
    });
    let colour = GlovePaint {
        package: source.package,
        paint,
        edge: if first_person {
            VIEWMODEL_EDGE
        } else {
            WEAPON_EDGE
        },
    };
    let glove_meshes = glove_model
        .as_ref()
        .map(|gloves| {
            let groups = first_person
                .then(|| require_group(gloves, "firstperson_default"))
                .transpose()?;
            Ok(group_meshes(gloves, groups))
        })
        .transpose()?;
    let arms_edge = if first_person {
        VIEWMODEL_EDGE
    } else {
        AGENT_EDGE
    };
    let mut parts = vec![(&model, meshes.as_slice(), arms_edge)];
    if let Some((glove_model, glove_meshes)) = glove_model.as_ref().zip(glove_meshes.as_ref()) {
        parts.push((glove_model, glove_meshes.as_slice(), colour.edge));
    }
    let mut assembled = assemble_parts(source, &model, &parts, false, &colour)?;
    model_metadata(
        &mut assembled,
        model_path,
        &model_bytes,
        &meshes,
        role,
        false,
    )?;
    Ok(assembled.into_model())
}

#[allow(
    clippy::too_many_arguments,
    reason = "appearance inputs and the model role"
)]
fn load_weapon_from_source(
    source: &Source,
    item: u16,
    paint: Option<(u32, u32, f32)>,
    sticker_slots: [Option<[u32; 7]>; 5],
    stattrak: bool,
    name_tag: bool,
    charm: Option<(u32, Option<[f32; 3]>)>,
    role: NativeModelRole,
) -> Result<NativeSkinnedModel> {
    let schema = source.schema()?;
    let model_path = schema
        .items
        .get(&item)
        .and_then(|item| item.model_player.as_deref())
        .filter(|model| model.starts_with("weapons/models/"))
        .ok_or_else(|| model_invalid(format!("item {item} is not a weapon")))?;
    let painted = paint
        .filter(|&(kit, ..)| kit != 0)
        .and_then(|(id, seed, wear)| {
            let kit = schema.paint_kits.get(&id)?;
            Some((
                PaintKit {
                    name: &kit.name,
                    composite_material_path: kit.composite_material_path.as_deref(),
                    wear_remap_min: kit.wear_remap_min,
                    wear_remap_max: kit.wear_remap_max,
                },
                kit.use_legacy_model,
                seed,
                (wear * 100.0).round() / 100.0,
            ))
        });
    let model_bytes = source.read(model_path)?;
    let model = parse_model_bytes(&model_bytes, model_path)?;
    let meshes = weapon_body(&model, painted.as_ref().map(|&(_, legacy, ..)| legacy));
    let legacy_group = mesh_group(&model, LEGACY_BODY);
    let legacy = meshes
        .iter()
        .any(|mesh| mesh.groups.is_some_and(|mask| mask & legacy_group != 0));
    let root = model
        .skeleton
        .iter()
        .position(|bone| bone.name.eq_ignore_ascii_case(WEAPON_ROOT))
        .or_else(|| {
            model.skeleton.iter().position(|bone| {
                bone.name.eq_ignore_ascii_case("weapon_hand_r")
                    || bone.name.eq_ignore_ascii_case("wpnhand_r")
            })
        })
        .ok_or_else(|| model_invalid(format!("item {item} has no bone {WEAPON_ROOT}")))?;
    let finish = painted.is_some() || sticker_slots.iter().any(Option::is_some);
    let edge = if role == NativeModelRole::FirstPerson && finish {
        WEAPON_FINISH_EDGE
    } else if role == NativeModelRole::FirstPerson {
        VIEWMODEL_EDGE
    } else {
        WEAPON_EDGE
    };
    let decals = stickers::Sticker::read(source, &model_bytes, &meshes, sticker_slots, edge)?;
    let colour = Painted {
        source,
        stickers: &decals,
        paint: painted
            .as_ref()
            .map(|(kit, _, seed, wear)| (kit, *seed, *wear)),
        edge,
    };
    let mut assembled = assemble(source, &model, &meshes, false, edge, &colour)?;
    model_metadata(
        &mut assembled,
        model_path,
        &model_bytes,
        &meshes,
        role,
        true,
    )?;
    assembled.attach_inv_bind = inverse_bind_world_rows(&assembled.bones, root);
    decorations::assemble_weapon_accessories(
        source,
        &model,
        legacy,
        &decorations::Accessories {
            stattrak,
            name_tag,
            charm,
        },
        edge.min(VIEWMODEL_EDGE),
        &mut assembled,
    )?;
    Ok(assembled.into_model())
}

fn model_metadata(
    assembled: &mut skinned::Assembled,
    path: &str,
    bytes: &[u8],
    meshes: &[&Mesh],
    role: NativeModelRole,
    weapon: bool,
) -> Result<()> {
    let resource = Resource::parse(bytes)?;
    let data = decode_kv3(resource.required(*b"DATA")?.data)?;
    let rig_refs = data
        .get("m_vecNmSkeletonRefs")
        .map(crate::Kv3Value::array)
        .transpose()?
        .unwrap_or_default();
    let rig = rig_refs.iter().find_map(|value| {
        let path = value.string().ok()?;
        let matches = if weapon {
            path.starts_with("animation/skeletons/weapons/")
        } else if role == NativeModelRole::FirstPerson {
            path == kit::VIEWMODEL
        } else {
            path == kit::SKELETON
        };
        matches.then(|| path.to_owned())
    });
    assembled.role = role;
    path.clone_into(&mut assembled.model_path);
    assembled.rig = rig;
    assembled.attachments = decorations::selected_attachments(&resource, meshes, &assembled.bones)?;
    Ok(())
}

fn mesh_group(model: &Model, name: &str) -> u64 {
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

fn require_group(model: &Model, name: &str) -> Result<u64> {
    let mask = mesh_group(model, name);
    if mask == 0 {
        return Err(model_invalid(format!("missing mesh group {name}")));
    }
    Ok(mask)
}

fn group_meshes(model: &Model, groups: Option<u64>) -> Vec<&Mesh> {
    model
        .meshes
        .iter()
        .filter(|mesh| match groups.zip(mesh.groups) {
            Some((groups, mask)) => mask & groups != 0,
            None => mesh.shown,
        })
        .collect()
}

fn agent_groups(model: &Model, mask: Option<u64>, glove: bool) -> Option<u64> {
    let group = |name| mesh_group(model, name);
    let default = group("thirdperson_default");
    let hidden = group("thirdperson_hide_default_gloves");
    let first = group("firstperson_default") | group("firstperson_hide_default_gloves");
    let selected = mask.filter(|mask| *mask != 0).map(|mask| {
        let extras = mask & !(first | default | hidden);
        let visible = mask & (default | hidden);
        extras
            | if visible == 0 && mask & first != 0 {
                default
            } else {
                visible
            }
    });
    if glove && hidden != 0 {
        return Some((selected.unwrap_or_default() & !default) | hidden);
    }
    selected.filter(|mask| *mask != 0)
}

pub(super) fn read_model(source: &Source, name: &str) -> Result<Model> {
    parse_model_bytes(&source.read(name)?, name)
}

fn parse_model_bytes(bytes: &[u8], name: &str) -> Result<Model> {
    Model::parse(bytes, Skinning::Read).map_err(|error| model_invalid(format!("{name}: {error}")))
}

/// The meshes of one weapon body.
pub(super) fn weapon_body(model: &Model, legacy: Option<bool>) -> Vec<&Mesh> {
    let old = mesh_group(model, LEGACY_BODY);
    let new = mesh_group(model, HD_BODY);
    let bodies = old | new;
    let selected = legacy
        .map(|legacy| if legacy { old } else { new })
        .filter(|&mask| mask != 0);
    model
        .meshes
        .iter()
        .filter(|mesh| {
            if bodies == 0 {
                return mesh.shown;
            }
            // Some VMDLs include a separate holster in the default mask. The
            // held-weapon mount consumes the body variant alone.
            mesh.groups.is_some_and(|groups| {
                selected.map_or(mesh.shown && groups & bodies != 0, |body| {
                    groups & body != 0
                })
            })
        })
        .collect()
}

/// Every material keeps its own colour texture.
pub(super) struct Unpainted;

impl Colour for Unpainted {
    fn bake(&self, _: &str) -> Result<Option<PaintBake>> {
        Ok(None)
    }
}

struct GlovePaint<'a> {
    package: &'a VpkArchive,
    paint: Option<(&'a str, u32, f32)>,
    edge: u32,
}

impl Colour for GlovePaint<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        let Some((kit, seed, wear)) = self.paint else {
            return Ok(None);
        };
        if !material.starts_with("characters/models/shared/arms/glove_") {
            return Ok(None);
        }
        bake_glove_paint(self.package, material, kit, seed, wear, self.edge)
    }
}

struct Painted<'a> {
    source: &'a Source<'a>,
    stickers: &'a [stickers::Sticker],
    paint: Option<(&'a PaintKit<'a>, u32, f32)>,
    edge: u32,
}

impl Colour for Painted<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        self.paint
            .map(|(kit, seed, wear)| {
                bake_paint(self.source.package, material, kit, seed, wear, self.edge)
            })
            .transpose()
            .map(Option::flatten)
    }

    fn stickers(&self, material: &str) -> &[stickers::Sticker] {
        if material.contains("sticker_gaps") {
            &[]
        } else {
            self.stickers
        }
    }
}
