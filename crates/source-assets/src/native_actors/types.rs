//! In-memory CS2 agent, weapon, material, attachment, and Animgraph2 kit structures.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::{
    cosmetics_spec::{NativeSphericalAnisotropy, NativeStickerFinish},
    physics::NativeRagdollPhysics,
};
use crate::{NativeAlphaMode, NativeTexture, map_render::pose::Motion};

mod surface;
pub use surface::{NativeActorDetailTexture, NativeActorSelfIllum};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeBoneTransform {
    pub rotation: [f32; 4],
    pub translation: [f32; 3],
    pub scale: f32,
}

impl NativeBoneTransform {
    pub const IDENTITY: Self = Self {
        rotation: [0.0, 0.0, 0.0, 1.0],
        translation: [0.0, 0.0, 0.0],
        scale: 1.0,
    };
}

impl Default for NativeBoneTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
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

impl From<NativeBoneTransform> for Motion {
    fn from(m: NativeBoneTransform) -> Self {
        Self {
            rotation: m.rotation,
            translation: m.translation,
            scale: m.scale,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeActorBone {
    pub name: String,
    pub parent: Option<usize>,
    pub bind: NativeBoneTransform,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeModelRole {
    #[default]
    ThirdPerson,
    FirstPerson,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeModelAttachment {
    pub name: String,
    pub bone_index: usize,
    pub local_position: [f32; 3],
    pub local_rotation: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NativeWeaponLabel {
    StatTrak,
    StatTrakKnife,
    NameTag,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum NativeIronsightOpacity {
    Constant { value: f32 },
    IronsightPower { exponent: f32 },
    IronsightScale { scale: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeSkinScattering {
    pub mask: usize,
    pub diffuse_falloff: usize,
    pub curvature_scale: f32,
    pub normal_softness: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeEyeballParams {
    pub albedo: usize,
    pub mask: usize,
    pub radius: f32,
    pub iris_size: f32,
    pub pupil_size: f32,
    pub hue_shift: f32,
    pub saturation: f32,
    pub walleye: [f32; 2],
    pub point_at_target: bool,
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent Source 2 material render flags"
)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeActorMaterial {
    pub albedo: Option<usize>,
    pub normal: Option<usize>,
    pub normal_roughness_in_blue: bool,
    pub ao: Option<usize>,
    pub ao_channel: u8,
    /// Packed surface with R roughness, G metalness, B AO and A cloth (characters)
    /// or pearlescence coverage (weapons).
    pub roughness_metalness: Option<usize>,
    pub metalness_range: [f32; 2],
    pub metalness_transition_bias: f32,
    /// True when the albedo texture's alpha channel carries metalness (e.g. glass or baked paint).
    pub metal_from_albedo_alpha: bool,
    /// Linear RGB sheen tint in `.0..3` and sheen scale in `.3` for `csgo_character` cloth.
    pub cloth_sheen: Option<[f32; 4]>,
    pub skin_sss: Option<NativeSkinScattering>,
    pub anisotropic_gloss: Option<usize>,
    /// Pole XYZ and rotation angle when spherical anisotropic tangents are enabled.
    pub spherical_anisotropy: Option<NativeSphericalAnisotropy>,
    /// Agent material with the `F_ANISOTROPIC_HAIR` feature.
    pub hair: bool,
    /// [`g_flHairGlossShift`, `g_flHairGlossRoughnessScale`, `g_flHairTransmission`].
    pub hair_gloss: [f32; 3],
    /// `g_tSssMask` texture for hair transmission (.x).
    pub hair_mask: Option<usize>,
    /// `csgo_weapon` `g_flPearlescentScale` controls the view-dependent albedo hue shift.
    pub pearlescent_scale: f32,
    pub eyeballs: Option<NativeEyeballParams>,
    /// `[avg_albedo_r, avg_albedo_g, avg_albedo_b, exposure]` for `F_DISTANCE_CONTRAST_ADJUSTMENT`.
    pub distance_contrast: Option<[f32; 4]>,
    pub self_illum: Option<NativeActorSelfIllum>,
    pub detail: Option<NativeActorDetailTexture>,
    pub alpha_mode: NativeAlphaMode,
    pub alpha_cutout: bool,
    pub alpha_cutoff: f32,
    pub additive: bool,
    pub unlit: bool,
    pub two_sided: bool,
    pub metalness: f32,
    pub reflectance: f32,
    /// sRGB RGB + alpha tint (for legacy uniform paths that linearize `tint.rgb`).
    pub tint: [f32; 4],
    /// Combined linear RGB tint multiplier (`model_tint` modulated by `instance_tint`).
    pub linear_tint: [f32; 3],
    pub ironsight_opacity: Option<NativeIronsightOpacity>,
    pub label: Option<NativeWeaponLabel>,
    /// Live holo/glitter sticker finish descriptors referencing explicit texture indices.
    pub sticker_finishes: Vec<NativeStickerFinish>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeActorDraw {
    pub first_index: u32,
    pub index_count: u32,
    pub material: usize,
}

/// Complete in-memory CS2 skinned (or weapon) model with GPU-ready BC/RGBA textures.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeSkinnedModel {
    pub ao_capsules: Vec<super::NativeAoCapsule>,
    pub twist_constraints: Vec<super::NativeTwistConstraint>,
    pub role: NativeModelRole,
    pub model_path: String,
    pub rig: Option<String>,
    pub attachments: Vec<NativeModelAttachment>,
    pub bones: Vec<NativeActorBone>,
    /// Per-bone inverse bind matrix in Source space (row-major 3x4).
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub inverse_binds: Vec<[[f32; 4]; 3]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub positions: Vec<[f32; 3]>,
    /// Authored `flSSSCurvature` for each vertex, when the draw binds the scalar stream.
    pub sss_curvatures: Vec<Option<f32>>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub normals: Vec<[f32; 3]>,
    /// Authored tangents in model space with the bitangent sign in `w` (VRF `GetBitangent`:
    /// `cross(N, T) * w`), parallel to `positions`; zero where a vertex has none and empty
    /// when no source mesh carried a tangent stream.
    #[serde(default, with = "crate::fast_serde::pod_vec")]
    pub tangents: Vec<[f32; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub uvs: Vec<[f32; 2]>,
    /// Second UV channel (sticker/decal layout) aligned 1:1 with `positions` when present.
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub uvs2: Vec<[f32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub joints: Vec<[u8; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub weights: Vec<[u8; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub indices: Vec<u32>,
    pub draws: Vec<NativeActorDraw>,
    pub materials: Vec<NativeActorMaterial>,
    pub textures: Vec<NativeTexture>,
    /// For weapons: inverse bind of the weapon's root/hand bone (row-major 3x4) to snap into `weapon_hand_r`.
    pub attach_inv_bind: [[f32; 4]; 3],
    /// Model-space bone matrices from the grenade's one-frame `thrown` sequence.
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub thrown_bones: Vec<[[f32; 4]; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativePoseClip {
    pub duration: f32,
    /// `frames[frame_idx][skeleton_bone_idx]` in parent-local Source coordinates.
    pub frames: Vec<Vec<NativeBoneTransform>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativePoseClass {
    Rifle,
    Pistol,
    Knife,
}

impl NativePoseClass {
    pub const ALL: [Self; 3] = [Self::Rifle, Self::Pistol, Self::Knife];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rifle => "rifle",
            Self::Pistol => "pistol",
            Self::Knife => "knife",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NativeMotion {
    Idle,
    IdleCrouch,
    Run,
    Walk,
    Crouch,
    Jump,
    JumpCrouch,
    TurnLeft,
    TurnRight,
    Plant,
    PlantCrouch,
    Defuse,
    DefuseCrouch,
    Flashed,
    FlashedCrouch,
    Death,
}

impl NativeMotion {
    pub const GAITS: [Self; 3] = [Self::Run, Self::Walk, Self::Crouch];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeDirection {
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Nw,
}

impl NativeDirection {
    pub const ALL: [Self; 8] = [
        Self::N,
        Self::Ne,
        Self::E,
        Self::Se,
        Self::S,
        Self::Sw,
        Self::W,
        Self::Nw,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::N => "n",
            Self::Ne => "ne",
            Self::E => "e",
            Self::Se => "se",
            Self::S => "s",
            Self::Sw => "sw",
            Self::W => "w",
            Self::Nw => "nw",
        }
    }
}

/// Authored normalized timing and named fields of one Animgraph2 clip event (e.g. `WPN_DROP_MAG`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeClipEvent {
    pub class: String,
    pub name: String,
    pub start: f32,
    pub duration: f32,
    pub strings: BTreeMap<String, String>,
}

/// One animation rig in [`NativeAnimationKit`]. Index `0` is `worldmodel.vnmskel`,
/// index `1` is `viewmodel.vnmskel`, and indices `2..` are weapon rigs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeKitSkeleton {
    pub path: String,
    pub names: Vec<String>,
    pub parents: Vec<Option<usize>>,
    pub bind: Vec<NativeBoneTransform>,
    /// Child skeleton index -> attachment bone index in this skeleton.
    pub secondary_mounts: BTreeMap<usize, usize>,
}

impl NativeKitSkeleton {
    #[must_use]
    pub fn bone(&self, name: &str) -> Option<usize> {
        self.names
            .iter()
            .position(|own| own.eq_ignore_ascii_case(name))
    }
}

/// Decoded animation track over one rig in [`NativeAnimationKit`], with optional
/// secondary tracks (e.g. weapon slide/magazine bones) and authored clip events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativePoseTrack {
    pub skeleton_id: usize,
    pub duration: f32,
    pub fps: f32,
    pub additive: bool,
    pub frames: Vec<Vec<NativeBoneTransform>>,
    pub secondary: Vec<Self>,
    pub events: Vec<NativeClipEvent>,
}

/// One class-level locomotion, stance, or action clip over `worldmodel.vnmskel`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeClassClip {
    pub name: String,
    pub class: NativePoseClass,
    pub motion: NativeMotion,
    pub direction: Option<NativeDirection>,
    pub duration: f32,
    pub fps: f32,
    /// Calibrated median planted-foot ground speed in Source units/sec (present for gaits).
    pub speed: Option<f32>,
    pub frames: Vec<Vec<NativeBoneTransform>>,
    pub secondary: Vec<NativePoseTrack>,
    pub events: Vec<NativeClipEvent>,
}

/// Per-weapon additive grip/stance delta (one standing frame and one crouched frame).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeWeaponDelta {
    pub name: String,
    pub stand: Vec<NativeBoneTransform>,
    pub crouch: Vec<NativeBoneTransform>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeWeaponReload {
    pub stand: String,
    pub crouch: String,
}

/// Weapon animation & model table entry keyed by CS2 item definition index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeWeaponEntry {
    pub item: u16,
    pub name: String,
    pub pose_class: NativePoseClass,
    pub delta: Option<String>,
    pub fire: Option<String>,
    pub reload: Option<NativeWeaponReload>,
    pub world_actions: BTreeMap<String, String>,
    pub viewmodel_actions: BTreeMap<String, String>,
    pub model: String,
}

/// Complete in-memory CS2 Animgraph2 animation kit: worldmodel, viewmodel, and weapon
/// skeletons; all 3 pose classes × 8-direction gaits + stances + actions with planted-foot
/// stride speeds; per-weapon additive stand/crouch deltas; world/viewmodel action clips
/// with clip events; and the item-definition weapon table.
pub(super) use super::nm::transitions::NativeAnimTransitionDurations;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeAnimationKit {
    pub skeletons: Vec<NativeKitSkeleton>,
    pub class_clips: Vec<NativeClassClip>,
    pub deltas: Vec<NativeWeaponDelta>,
    pub action_clips: BTreeMap<String, NativePoseTrack>,
    pub weapons: Vec<NativeWeaponEntry>,
    /// Authored `worldmodel.vnmgraph_c` transition durations.
    #[serde(default)]
    pub transition_durations: NativeAnimTransitionDurations,
}

impl NativeAnimationKit {
    #[must_use]
    pub fn world_skeleton(&self) -> Option<&NativeKitSkeleton> {
        self.skeletons.first()
    }

    #[must_use]
    pub fn viewmodel_skeleton(&self) -> Option<&NativeKitSkeleton> {
        self.skeletons.get(1)
    }

    #[must_use]
    pub fn skeleton_by_path(&self, path: &str) -> Option<(usize, &NativeKitSkeleton)> {
        self.skeletons
            .iter()
            .enumerate()
            .find(|(_, skel)| skel.path.eq_ignore_ascii_case(path))
    }

    #[must_use]
    pub fn class_clip(
        &self,
        class: NativePoseClass,
        motion: NativeMotion,
        direction: Option<NativeDirection>,
    ) -> Option<&NativeClassClip> {
        self.class_clips.iter().find(|clip| {
            clip.class == class && clip.motion == motion && clip.direction == direction
        })
    }

    #[must_use]
    pub fn delta(&self, name: &str) -> Option<&NativeWeaponDelta> {
        self.deltas.iter().find(|delta| delta.name == name)
    }

    #[must_use]
    pub fn action_clip(&self, name: &str) -> Option<&NativePoseTrack> {
        self.action_clips.get(name)
    }

    #[must_use]
    pub fn weapon_by_item(&self, item_def: u16) -> Option<&NativeWeaponEntry> {
        self.weapons.iter().find(|weapon| weapon.item == item_def)
    }

    #[must_use]
    pub fn weapon_by_name(&self, name: &str) -> Option<&NativeWeaponEntry> {
        self.weapons.iter().find(|weapon| weapon.name == name)
    }
}

/// Ready-to-upload CS2 agents, weapons, and full animation kit loaded directly from `pak01_dir.vpk`.
#[derive(Debug, Serialize, Deserialize)]
pub struct NativeActorPack {
    pub ao_lut: Option<super::NativeAoLut>,
    pub skeleton_names: Vec<String>,
    pub skeleton_parents: Vec<Option<usize>>,
    pub skeleton_bind: Vec<NativeBoneTransform>,
    pub clips: HashMap<String, NativePoseClip>,
    pub kit: NativeAnimationKit,
    pub ct_agent: NativeSkinnedModel,
    pub t_agent: NativeSkinnedModel,
    pub ct_ragdoll_physics: Option<NativeRagdollPhysics>,
    pub t_ragdoll_physics: Option<NativeRagdollPhysics>,
    pub weapons: HashMap<String, NativeSkinnedModel>,
}
