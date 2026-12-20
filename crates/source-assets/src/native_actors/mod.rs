//! Direct in-memory CS2 agent, glove, weapon skin, sticker, accessory,
//! first-person viewmodel, and full Animgraph2 animation kit loader for `vibe-cs-renderer`.
//!
//! Reads agents (`m_nPawnCharacterDefIndex`), custom gloves with 4-layer `.vcompmat`
//! textile/wear baking, weapons with `.vcompmat` paint kit recipes, 5-slot UV2 stickers
//! (including holo/glitter/foil finishes), physical StatTrak/NameTag/Charm sub-meshes,
//! MDAT attachments, and full Animgraph2 skeletons/clips directly from `pak01_dir.vpk`
//! into Rust structs with zero intermediate `.vskm`/`.vpkt` container serialization.

mod ao_proxy;
mod cosmetics_spec;
mod decorations;
mod items;
mod kit;
mod loader;
mod markup;
mod nametag;
mod nm;
mod physics;
mod skinned;
mod skins;
mod stickers;
mod twists;
pub use ao_proxy::{NativeAoCapsule, NativeAoLut};
pub use twists::NativeTwistConstraint;
#[cfg(test)]
mod tests;
mod types;

use std::collections::HashMap;

use rayon::prelude::*;

pub use cosmetics_spec::{
    CharmCacheKey, CharmSpec, GloveCacheKey, GloveSpec, NativeSphericalAnisotropy,
    NativeStickerFinish, NativeStickerFinishKind, PaintCacheKey, PaintSpec, StickerSlotKey,
    StickerSlotSpec,
};
pub use nametag::{NAMETAG_MAX_CHARS, NAMETAG_TEXTURE_SIZE, NametagText, rasterize_nametag};
pub use physics::{
    NativeRagdollBody, NativeRagdollCapsule, NativeRagdollDynamics, NativeRagdollJoint,
    NativeRagdollJointKind, NativeRagdollPhysics, NativeRagdollSphere,
};
pub use types::{
    NativeActorBone, NativeActorDetailTexture, NativeActorDraw, NativeActorMaterial,
    NativeActorPack, NativeActorSelfIllum, NativeAnimationKit, NativeBoneTransform,
    NativeClassClip, NativeClipEvent, NativeDirection, NativeEyeballParams, NativeIronsightOpacity,
    NativeKitSkeleton, NativeModelAttachment, NativeModelRole, NativeMotion, NativePoseClass,
    NativePoseClip, NativePoseTrack, NativeSkinScattering, NativeSkinnedModel, NativeWeaponDelta,
    NativeWeaponEntry, NativeWeaponLabel, NativeWeaponReload,
};

pub(super) use loader::read_model;
#[cfg(test)]
use loader::{agent_groups, weapon_body};
use loader::{
    agent_model_path, load_agent_from_source, load_default_agent, load_weapon_from_source,
};

use crate::{Cs2AssetStore, Result, SourceAssetError, VpkArchive, read_compiled_resource};

const DEFAULT_CT_AGENT_ID: u16 = 5037; // ctm_sas
const DEFAULT_T_AGENT_ID: u16 = 5036; // tm_phoenix
const FALLBACK_CT_MODEL: &str = "agents/models/ctm_sas/ctm_sas.vmdl";
const FALLBACK_T_MODEL: &str = "agents/models/tm_phoenix/tm_phoenix.vmdl";

const AGENT_EDGE: u32 = 512;
const WEAPON_EDGE: u32 = 256;
const VIEWMODEL_EDGE: u32 = 1024;
const WEAPON_FINISH_EDGE: u32 = 2048;

/// Competitive CS2 weapons and equipment preloaded for third-person player hands & C4.
const STANDARD_WEAPONS: &[&str] = &[
    "item_defuser",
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

    /// Loads the ragdoll for a model path such as [`NativeSkinnedModel::model_path`].
    /// Returns `None` when the model contains no ragdoll joints.
    pub fn load_native_ragdoll_physics(
        &self,
        model_path: &str,
    ) -> Result<Option<NativeRagdollPhysics>> {
        with_source(self, |source| {
            let bytes = source.read(model_path.strip_suffix("_c").unwrap_or(model_path))?;
            physics::read(source, &bytes)
        })
    }

    /// Loads any CS2 agent (`m_nPawnCharacterDefIndex`) directly into memory, supporting
    /// `mesh_group_mask`, custom gloves with 4-layer `.vcompmat` paint/wear baking, and
    /// 1024px first-person viewmodel arms (`firstperson_default` / `firstperson_hide_default_gloves`).
    pub fn load_native_agent(
        &self,
        character_def: u16,
        mesh_group_mask: Option<u64>,
        glove: Option<GloveSpec>,
        first_person: bool,
    ) -> Result<NativeSkinnedModel> {
        with_source(self, |source| {
            let role = if first_person {
                NativeModelRole::FirstPerson
            } else {
                NativeModelRole::ThirdPerson
            };
            let schema = source.schema()?;
            let path = agent_model_path(&schema, character_def, None)?;
            let bytes = source.read(path)?;
            load_agent_from_source(source, path, &bytes, mesh_group_mask, glove, role)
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
        paint: Option<PaintSpec>,
        stickers: [Option<StickerSlotSpec>; 5],
        stattrak: bool,
        nametag: Option<NametagText>,
        charm: Option<CharmSpec>,
        first_person: bool,
        material_group: Option<&str>,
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
                material_group,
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
                || load_default_agent(source, &schema, DEFAULT_CT_AGENT_ID, FALLBACK_CT_MODEL),
                || load_default_agent(source, &schema, DEFAULT_T_AGENT_ID, FALLBACK_T_MODEL),
            );
            let (ct_agent, ct_ragdoll_physics) = ct_res?;
            let (t_agent, t_ragdoll_physics) = t_res?;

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
                        None,
                        None,
                        NativeModelRole::ThirdPerson,
                        None,
                    )
                    .ok()?;
                    Some((name.to_owned(), model))
                })
                .collect();

            Ok(NativeActorPack {
                ao_lut: self.load_native_ao_lut()?,
                skeleton_names,
                skeleton_parents,
                skeleton_bind,
                clips,
                kit,
                ct_agent,
                t_agent,
                ct_ragdoll_physics,
                t_ragdoll_physics,
                weapons,
            })
        })
    }
}
