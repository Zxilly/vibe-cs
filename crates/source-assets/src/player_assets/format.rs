//! The two player asset kinds, each in the shared
//! [container](crate::container). Every number in the binary section is a
//! little endian `f32` unless a member says otherwise. Positions are Source
//! units with Z up; a quaternion is `x, y, z, w`.
//!
//! **`VPKT` v3, the player kit.** One per installation.
//! - `skeletons`: indexed native rigs. World and viewmodel come first,
//!   followed by the weapon rigs referenced by secondary tracks.
//! - `clips`: per pose class (`rifle`, `pistol`, `knife`) the `idle` and
//!   `idleCrouch` stances and the `run`, `walk` and `crouch` gaits in eight
//!   directions (`n`, `ne`, ... `nw`, relative to where the player faces). Each
//!   has its frame count, duration, frames per second and, for a gait, the
//!   speed in units per second of a foot planted on the ground.
//!   A gait loops over `duration`: its last frame repeats its first.
//! - `deltas`: per weapon animation folder, one additive frame to add to the
//!   class's standing and one to its crouched pose:
//!   `t = base.t + delta.t`, `q = base.q * delta.q`, `s = base.s + delta.s`.
//! - `actionClips`: native world and viewmodel actions with their skeleton
//!   index, frame count, duration, additive flag, secondary tracks and events.
//! - `weapons`: per item definition index, the pose class, the optional
//!   delta and action clip names, and the model the weapon artifact is built
//!   from.
//!
//! Bind, delta and class poses hold frame-major f32 translations, rotations
//! and scales. Action tracks use bone-major packed views with constant
//! channels stored once and animated channels quantized to 16 bits.
//!
//! **`VSKM` v5, a skinned model**: an agent, or a weapon. One vertex list,
//! one index list, and draws over ranges of it.
//! - `role`, `modelPath` and `rig`: the presentation and native resource
//!   identities. Named `attachments` carry a bone index and local transform.
//! - `skeleton`: the model's own bones, its bind pose as a one-frame pose, and
//!   `inverseBinds`, one column major 4x4 matrix per bone from model space at
//!   bind into the bone's space. A vertex is placed at
//!   `sum(weight * world(joint) * inverseBind(joint) * position)`.
//! - per vertex: `positions` (3 floats), `normals` (3 floats, smooth),
//!   `uvs` (2 floats), `joints` (4 bytes, bones of this skeleton) and
//!   `weights` (4 unsigned normalised bytes).
//! - `indices`: `width` 2 or 4 bytes each, counter-clockwise front faces.
//! - `draws`: `first` index and index `count` over one material.
//! - `materials`: a colour `texture` (sRGB) or `null` for white; `tint`, a
//!   linear multiplier of that colour; the `alpha` mode (`opaque`, `test`
//!   drawing where alpha reaches `alphaCutoff`, `blend`, adding the colour
//!   instead of mixing it when `additive`); `twoSided`; and `metal`: `none`, or
//!   `alpha` when the texture's alpha is metalness. Weapon bodies carry linear
//!   `HemiOct` `normal` (RG) and packed roughness, metalness and occlusion (RGB).
//!   `occlusion` names the packed map for blue AO or a separate map for red AO.
//!   Glass with `normalRoughnessInBlue` reads roughness from the normal map's B.
//!   `anisotropicGloss` retains the two linear roughness axes in RG.
//!   `skinScattering` references a linear mask (G), the sRGB diffuse falloff
//!   lookup, and the material's curvature scale and per-channel normal softness.
//! - `textures`: the map scene's mip layout. A two-channel normal or
//!   roughness/metalness texture may retain its native BC5 blocks. Baked
//!   RGBA8 levels can carry `lz4Length` for their lossless on-disk size;
//! - Optional `stickerFinishMasks` on weapons references a material and its
//!   first texture descriptor. The RGBA8 descriptor is eight little-endian
//!   f32 values per row. Each row describes one live sticker layer, with a
//!   projected coverage/coordinate texture then a spectrum (type 0), or a
//!   projected texture, flake normal and sticker colour (type 1). Rows and
//!   their textures have matching order.
//!   `length` remains their upload size. `xorTexture` identifies an earlier
//!   texture of the same shape when the block stores a sticker delta.
//! - `attach`: on a weapon, the inverse of the bind world matrix of its root
//!   bone `weapon`, column major, so that
//!   `weaponToPlayer = world(player bone 'wpn') x attach`; `null` on an agent.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use super::{
    PLAYER_ASSET_MAX_BYTES,
    kit::{SKELETON, VIEWMODEL},
    nm::{self, ClipEvent},
    skinned::ModelManifest,
};
use crate::{
    Result,
    container::{Encoding, Format},
};

pub(super) const KIT: Format = Format {
    magic: *b"VPKT",
    version: 3,
    limit: PLAYER_ASSET_MAX_BYTES,
    label: "player kit",
    bytes_label: "player kit bytes",
};

pub(super) const MODEL: Format = Format {
    magic: *b"VSKM",
    version: 5,
    limit: PLAYER_ASSET_MAX_BYTES,
    label: "player model",
    bytes_label: "player model bytes",
};

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ModelTexture {
    pub(super) encoding: Encoding,
    pub(super) mips: Vec<ModelMip>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModelMip {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) offset: usize,
    pub(super) length: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) lz4_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) xor_texture: Option<usize>,
}

impl ModelMip {
    fn stored_length(&self) -> usize {
        self.lz4_length.unwrap_or(self.length)
    }

    #[cfg(test)]
    pub(super) fn level(
        model: &SkinnedModel,
        texture: usize,
        level: usize,
        binary: &[u8],
    ) -> Vec<u8> {
        let mip = &model.textures[texture].mips[level];
        let stored = &binary[mip.offset..mip.offset + mip.stored_length()];
        let mut bytes = mip.lz4_length.map_or_else(
            || stored.to_vec(),
            |_| lz4_flex::block::decompress(stored, mip.length).expect("lossless texture level"),
        );
        if let Some(base) = mip.xor_texture {
            for (byte, base) in bytes
                .iter_mut()
                .zip(Self::level(model, base, level, binary))
            {
                *byte ^= base;
            }
        }
        bytes
    }
}

/// `frames x bones` transforms, frame after frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Pose {
    /// Three floats each.
    pub(super) translations: usize,
    /// Four floats each.
    pub(super) rotations: usize,
    /// One float each.
    pub(super) scales: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Skeleton {
    pub(super) bones: Vec<String>,
    /// `-1` for a root; otherwise an earlier bone.
    pub(super) parents: Vec<i32>,
    /// One frame.
    pub(super) bind: Pose,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ModelRole {
    #[default]
    ThirdPerson,
    FirstPerson,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct KitSkeleton {
    pub(super) path: String,
    #[serde(flatten)]
    pub(super) skeleton: Skeleton,
    /// Child rig index to the parent rig's attachment bone.
    pub(super) secondary_mounts: BTreeMap<usize, usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PoseClass {
    Rifle,
    Pistol,
    Knife,
}

impl PoseClass {
    pub(super) const ALL: [Self; 3] = [Self::Rifle, Self::Pistol, Self::Knife];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Rifle => "rifle",
            Self::Pistol => "pistol",
            Self::Knife => "knife",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Motion {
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

impl Motion {
    pub(super) const GAITS: [Self; 3] = [Self::Run, Self::Walk, Self::Crouch];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Direction {
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Nw,
}

impl Direction {
    pub(super) const ALL: [Self; 8] = [
        Self::N,
        Self::Ne,
        Self::E,
        Self::Se,
        Self::S,
        Self::Sw,
        Self::W,
        Self::Nw,
    ];

    pub(super) const fn name(self) -> &'static str {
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

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Clip {
    /// The source clip, such as `run_ne_rifle`.
    pub(super) name: String,
    pub(super) class: PoseClass,
    pub(super) motion: Motion,
    /// Non-null for gaits.
    pub(super) direction: Option<Direction>,
    pub(super) frames: usize,
    /// Seconds from the first frame to the last.
    pub(super) duration: f32,
    /// `(frames - 1) / duration`, zero for a single frame.
    pub(super) fps: f32,
    /// Units per second a planted foot moves along the ground; `null` for the
    /// other clips.
    pub(super) speed: Option<f32>,
    pub(super) pose: Pose,
    pub(super) secondary: Vec<PoseTrack>,
    pub(super) events: Vec<ClipEvent>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Delta {
    /// Such as `ak`, from `idle_ak`.
    pub(super) name: String,
    /// One frame each.
    pub(super) stand: Pose,
    pub(super) crouch: Pose,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ActionClip {
    pub(super) name: String,
    #[serde(flatten)]
    pub(super) track: PoseTrack,
}

/// Per bone: one byte of animated-channel flags, followed by X/Y/Z
/// translation, X/Y/Z/W rotation, and scale. A constant is one f32.
/// An animated component is f32 minimum, f32 range, and one u16 per frame.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct PackedPose {
    pub(super) offset: usize,
    pub(super) length: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PoseTrack {
    pub(super) skeleton_id: usize,
    pub(super) frames: usize,
    pub(super) duration: f32,
    pub(super) fps: f32,
    pub(super) additive: bool,
    pub(super) pose: PackedPose,
    pub(super) secondary: Vec<Self>,
    pub(super) events: Vec<ClipEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Reload {
    pub(super) stand: String,
    pub(super) crouch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Weapon {
    pub(crate) item: u16,
    /// Such as `weapon_ak47`.
    pub(crate) name: String,
    pub(crate) pose_class: PoseClass,
    pub(crate) delta: Option<String>,
    pub(super) fire: Option<String>,
    pub(super) reload: Option<Reload>,
    pub(super) world_actions: BTreeMap<String, String>,
    pub(super) viewmodel_actions: BTreeMap<String, String>,
    /// The model, whose `body_hd` and `body_legacy` mesh groups are the bodies.
    pub(crate) model: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Kit {
    pub(super) skeletons: Vec<KitSkeleton>,
    pub(super) clips: Vec<Clip>,
    pub(super) deltas: Vec<Delta>,
    pub(super) action_clips: Vec<ActionClip>,
    pub(super) weapons: Vec<Weapon>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Attachment {
    pub(super) name: String,
    pub(super) bone_index: usize,
    pub(super) local_position: [f32; 3],
    pub(super) local_rotation: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Alpha {
    Opaque,
    /// Drawn where the texture's alpha is at least one half.
    Test,
    Blend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Metal {
    None,
    /// The texture's alpha is metalness.
    Alpha,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Label {
    StatTrak,
    StatTrakKnife,
    NameTag,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkinScattering {
    pub(super) mask: usize,
    pub(super) diffuse_falloff: usize,
    pub(super) curvature_scale: f32,
    pub(super) normal_softness: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SurfaceMaps {
    pub(super) normal: Option<usize>,
    pub(super) normal_roughness_in_blue: bool,
    pub(super) roughness_metalness: Option<usize>,
    pub(super) occlusion: Option<usize>,
    pub(super) metalness_range: [f32; 2],
    pub(super) metalness_transition_bias: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) anisotropic_gloss: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) spherical_anisotropy: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) skin_scattering: Option<SkinScattering>,
}

impl Default for SurfaceMaps {
    fn default() -> Self {
        Self {
            normal: None,
            normal_roughness_in_blue: false,
            roughness_metalness: None,
            occlusion: None,
            metalness_range: [0.0; 2],
            metalness_transition_bias: 2.0,
            anisotropic_gloss: None,
            spherical_anisotropy: None,
            skin_scattering: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Material {
    pub(super) texture: Option<usize>,
    #[serde(flatten)]
    pub(super) surface: SurfaceMaps,
    /// Linear, `[1, 1, 1]` when the material does not tint.
    pub(super) tint: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sheen: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) eyes: Option<Eyes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) distance_contrast: Option<DistanceContrast>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) opacity: Option<Opacity>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) unlit: bool,
    pub(super) alpha: Alpha,
    /// What `test` compares alpha with; one half for the other modes.
    pub(super) alpha_cutoff: f32,
    /// A `blend` that adds its colour, scaled by alpha.
    pub(super) additive: bool,
    pub(super) two_sided: bool,
    pub(super) metal: Metal,
    pub(super) label: Option<Label>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub(super) enum Opacity {
    Constant { value: f32 },
    IronsightPower { exponent: f32 },
    IronsightScale { scale: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Eyes {
    pub(super) albedo: usize,
    pub(super) mask: usize,
    pub(super) radius: f32,
    pub(super) iris_size: f32,
    pub(super) pupil_size: f32,
    pub(super) hue_shift: f32,
    pub(super) saturation: f32,
    pub(super) walleye: [f32; 2],
    pub(super) point_at_target: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DistanceContrast {
    pub(super) exposure: f32,
    pub(super) average_albedo: [f32; 3],
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Indices {
    pub(super) offset: usize,
    pub(super) count: usize,
    /// Bytes per index, 2 or 4.
    pub(super) width: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Draw {
    pub(super) first: usize,
    pub(super) count: usize,
    pub(super) material: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkinnedModel {
    pub(super) role: ModelRole,
    pub(super) model_path: String,
    pub(super) rig: Option<String>,
    pub(super) attachments: Vec<Attachment>,
    pub(super) skeleton: Skeleton,
    /// Sixteen floats per bone.
    pub(super) inverse_binds: usize,
    pub(super) vertex_count: usize,
    pub(super) positions: usize,
    pub(super) normals: usize,
    pub(super) uvs: usize,
    pub(super) joints: usize,
    pub(super) weights: usize,
    pub(super) indices: Indices,
    pub(super) draws: Vec<Draw>,
    pub(super) materials: Vec<Material>,
    pub(super) textures: Vec<ModelTexture>,
    pub(super) attach: Option<[f32; 16]>,
}

/// Index 65535 restarts a primitive in WebGL2, so 16-bit indices name fewer.
pub(super) const MAX_SHORT_VERTICES: usize = 65_535;
fn check_pose(binary: &[u8], format: &Format, pose: Pose, transforms: usize) -> Result<()> {
    for (offset, width) in [
        (pose.translations, 12),
        (pose.rotations, 16),
        (pose.scales, 4),
    ] {
        let size = transforms
            .checked_mul(width)
            .ok_or_else(|| format.invalid("pose size"))?;
        format.view(binary, offset, size)?;
    }
    Ok(())
}

fn check_skeleton(binary: &[u8], format: &Format, skeleton: &Skeleton) -> Result<()> {
    let count = skeleton.bones.len();
    let ordered = skeleton
        .parents
        .iter()
        .zip(0..)
        .all(|(&parent, own)| parent == -1 || (0..own).contains(&parent));
    if count == 0
        || count > nm::MAX_BONES
        || skeleton.parents.len() != count
        || !ordered
        || skeleton.bones.iter().any(String::is_empty)
        || skeleton.bones.iter().collect::<BTreeSet<_>>().len() != count
    {
        return Err(format.invalid("skeleton"));
    }
    check_pose(binary, format, skeleton.bind, count)
}

impl PackedPose {
    pub(super) fn channels(
        self,
        binary: &[u8],
        frames: usize,
        bones: usize,
        mut channel: impl FnMut(usize, usize, f32, f32, &[u8]),
    ) -> Result<()> {
        fn float(data: &mut &[u8]) -> Option<f32> {
            let (bytes, rest) = data.split_first_chunk::<4>()?;
            *data = rest;
            let value = f32::from_le_bytes(*bytes);
            value.is_finite().then_some(value)
        }
        let invalid = || KIT.invalid("packed pose");
        let mut data = KIT.view(binary, self.offset, self.length)?;
        for bone in 0..bones {
            let (&flags, rest) = data.split_first().ok_or_else(invalid)?;
            data = rest;
            for component in 0..8 {
                let min = float(&mut data).ok_or_else(invalid)?;
                let (range, samples) = if flags & (1 << component) != 0 {
                    let range = float(&mut data).ok_or_else(invalid)?;
                    if frames < 2 || range <= 0.0 || !(min + range).is_finite() {
                        return Err(invalid());
                    }
                    let (samples, rest) = data.split_at_checked(frames * 2).ok_or_else(invalid)?;
                    data = rest;
                    (range, samples)
                } else {
                    (0.0, &[][..])
                };
                channel(bone, component, min, range, samples);
            }
        }
        if !data.is_empty() {
            return Err(invalid());
        }
        Ok(())
    }
}

fn check_track(
    binary: &[u8],
    track: &PoseTrack,
    skeletons: &[KitSkeleton],
    secondary: bool,
    depth: usize,
    decoded: &mut usize,
) -> Result<()> {
    let invalid = || KIT.invalid("animation track");
    let skeleton = skeletons.get(track.skeleton_id).ok_or_else(invalid)?;
    let bones = skeleton.skeleton.bones.len();
    if depth > 4
        || secondary != (track.skeleton_id >= 2)
        || !(1..=nm::MAX_FRAMES).contains(&track.frames)
        || !track.duration.is_finite()
        || !track.fps.is_finite()
        || (track.frames == 1 && (track.duration < 0.0 || track.fps != 0.0))
        || (track.frames > 1 && (track.duration <= 0.0 || track.fps <= 0.0))
    {
        return Err(invalid());
    }
    *decoded += track.frames * bones;
    if *decoded > 8_000_000 {
        return Err(KIT.invalid("decoded pose sample budget"));
    }
    track
        .pose
        .channels(binary, track.frames, bones, |_, _, _, _, _| {})?;
    check_metadata(
        binary,
        &track.secondary,
        &track.events,
        skeletons,
        depth,
        decoded,
    )
}

fn check_metadata(
    binary: &[u8],
    secondary: &[PoseTrack],
    events: &[ClipEvent],
    skeletons: &[KitSkeleton],
    depth: usize,
    decoded: &mut usize,
) -> Result<()> {
    if secondary.len() > nm::MAX_SECONDARIES
        || events.len() > nm::MAX_EVENTS
        || !events.iter().all(ClipEvent::valid)
    {
        return Err(KIT.invalid("clip metadata"));
    }
    for track in secondary {
        check_track(binary, track, skeletons, true, depth + 1, decoded)?;
    }
    Ok(())
}

/// The manifest and binary section of a kit whose views and references hold.
pub(super) fn parse_kit(bytes: &[u8]) -> Result<(Kit, &[u8])> {
    let (kit, binary): (Kit, _) = KIT.open(bytes)?;
    if kit.skeletons.len() > 256
        || kit.skeletons.first().is_none_or(|rig| rig.path != SKELETON)
        || kit.skeletons.get(1).is_none_or(|rig| rig.path != VIEWMODEL)
    {
        return Err(KIT.invalid("skeleton table"));
    }
    let mut rig_paths = BTreeSet::new();
    for (id, rig) in kit.skeletons.iter().enumerate() {
        check_skeleton(binary, &KIT, &rig.skeleton)?;
        if !rig.path.ends_with(".vnmskel")
            || !rig_paths.insert(&rig.path)
            || rig.secondary_mounts.iter().any(|(&child, &bone)| {
                child < 2
                    || child == id
                    || child >= kit.skeletons.len()
                    || bone >= rig.skeleton.bones.len()
            })
        {
            return Err(KIT.invalid("skeleton identity or secondary mount"));
        }
    }
    let bones = kit.skeletons[0].skeleton.bones.len();
    let mut decoded = 0;
    for clip in &kit.clips {
        let stance = !Motion::GAITS.contains(&clip.motion);
        let numbers = [clip.duration, clip.fps, clip.speed.unwrap_or(0.0)];
        if !(1..=nm::MAX_FRAMES).contains(&clip.frames)
            || clip.name.is_empty()
            || numbers
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
            || stance != clip.direction.is_none()
            || stance != clip.speed.is_none()
        {
            return Err(KIT.invalid(format!("clip {}", clip.name)));
        }
        let transforms = clip
            .frames
            .checked_mul(bones)
            .ok_or_else(|| KIT.invalid(format!("clip {}", clip.name)))?;
        check_pose(binary, &KIT, clip.pose, transforms)?;
        check_metadata(
            binary,
            &clip.secondary,
            &clip.events,
            &kit.skeletons,
            0,
            &mut decoded,
        )?;
    }
    for (index, delta) in kit.deltas.iter().enumerate() {
        if kit.deltas[..index]
            .iter()
            .any(|other| other.name == delta.name)
        {
            return Err(KIT.invalid(format!("delta {} twice", delta.name)));
        }
        check_pose(binary, &KIT, delta.stand, bones)?;
        check_pose(binary, &KIT, delta.crouch, bones)?;
    }
    let mut actions = BTreeMap::new();
    for clip in &kit.action_clips {
        if clip.name.is_empty() || actions.insert(clip.name.as_str(), &clip.track).is_some() {
            return Err(KIT.invalid(format!("action clip {}", clip.name)));
        }
        check_track(binary, &clip.track, &kit.skeletons, false, 0, &mut decoded)?;
    }
    let action_is = |name: &str, additive: bool| {
        actions
            .get(name)
            .is_some_and(|track| track.skeleton_id == 0 && track.additive == additive)
    };
    let posed = |class: PoseClass, motion: Motion| {
        kit.clips
            .iter()
            .any(|clip| clip.class == class && clip.motion == motion)
    };
    let mut items = BTreeSet::new();
    for weapon in &kit.weapons {
        let delta_known = weapon
            .delta
            .as_ref()
            .is_none_or(|name| kit.deltas.iter().any(|delta| &delta.name == name));
        let fire_known = weapon
            .fire
            .as_deref()
            .is_none_or(|name| action_is(name, true));
        let reload_known = weapon.reload.as_ref().is_none_or(|reload| {
            action_is(&reload.stand, false) && action_is(&reload.crouch, false)
        });
        let bindings = [&weapon.world_actions, &weapon.viewmodel_actions];
        if !items.insert(weapon.item)
            || bindings.into_iter().enumerate().any(|(rig, bindings)| {
                bindings.iter().any(|(action, name)| {
                    action.is_empty()
                        || actions
                            .get(name.as_str())
                            .is_none_or(|track| track.skeleton_id != rig)
                })
            })
            || !delta_known
            || !fire_known
            || !reload_known
            || !posed(weapon.pose_class, Motion::Idle)
            || !posed(weapon.pose_class, Motion::IdleCrouch)
        {
            return Err(KIT.invalid(format!("weapon {}", weapon.item)));
        }
    }
    Ok((kit, binary))
}

/// The manifest and binary section of a skinned model whose views and
/// references hold, an agent's when `weapon` is false.
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "bundle paths use canonical lowercase Source resource suffixes"
)]
pub(super) fn parse_model(bytes: &[u8], weapon: bool) -> Result<(SkinnedModel, &[u8])> {
    let (
        ModelManifest {
            model,
            sticker_finish_masks,
        },
        binary,
    ) = MODEL.open(bytes)?;
    let invalid = |what: &str| MODEL.invalid(what);
    check_skeleton(binary, &MODEL, &model.skeleton)?;
    let bones = model.skeleton.bones.len();
    let mut attachment_names = BTreeSet::new();
    if !model.model_path.ends_with(".vmdl")
        || model
            .rig
            .as_ref()
            .is_some_and(|path| !path.ends_with(".vnmskel"))
        || (!weapon
            && model.role == ModelRole::FirstPerson
            && model.rig.as_deref() != Some(VIEWMODEL))
        || model.attachments.len() > 512
        || model.attachments.iter().any(|attachment| {
            attachment.name.is_empty()
                || !attachment_names.insert(&attachment.name)
                || attachment.bone_index >= bones
                || !attachment
                    .local_position
                    .iter()
                    .chain(&attachment.local_rotation)
                    .all(|value| value.is_finite())
        })
    {
        return Err(invalid("model identity or attachment"));
    }
    MODEL.view(binary, model.inverse_binds, bones * 64)?;
    let vertices = model.vertex_count;
    if vertices == 0 || vertices > binary.len() / 12 {
        return Err(invalid("no vertices"));
    }
    MODEL.view(binary, model.positions, vertices * 12)?;
    MODEL.view(binary, model.normals, vertices * 12)?;
    MODEL.view(binary, model.uvs, vertices * 8)?;
    MODEL.view(binary, model.weights, vertices * 4)?;
    let joints = MODEL.view(binary, model.joints, vertices * 4)?;
    if joints.iter().any(|&joint| usize::from(joint) >= bones) {
        return Err(invalid("joint outside the skeleton"));
    }

    let Indices {
        offset,
        count,
        width,
    } = model.indices;
    let length = count
        .checked_mul(width)
        .ok_or_else(|| invalid("index length"))?;
    let indices = MODEL.view(binary, offset, length)?;
    let highest = match width {
        2 if vertices <= MAX_SHORT_VERTICES => indices
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| u32::from(u16::from_le_bytes(*bytes)))
            .max(),
        4 => indices
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| u32::from_le_bytes(*bytes))
            .max(),
        _ => return Err(invalid("index width")),
    };
    if count == 0
        || !count.is_multiple_of(3)
        || highest.is_none_or(|index| index as usize >= vertices)
    {
        return Err(invalid("indices"));
    }

    let max_texture_edge = if weapon && model.role == ModelRole::FirstPerson {
        super::WEAPON_FINISH_EDGE
    } else if model.role == ModelRole::FirstPerson {
        super::VIEWMODEL_EDGE
    } else {
        super::AGENT_EDGE
    };
    let mut decoded_bytes = 0;
    for (index, texture) in model.textures.iter().enumerate() {
        if texture.mips.is_empty()
            || !(texture.encoding.is_colour()
                || matches!(texture.encoding, Encoding::R8 | Encoding::Bc5))
        {
            return Err(invalid("texture"));
        }
        let mut previous = None;
        for (level, mip) in texture.mips.iter().enumerate() {
            if mip.width == 0
                || mip.height == 0
                || mip.width > max_texture_edge
                || mip.height > max_texture_edge
                || mip.length != texture.encoding.level_bytes(mip.width, mip.height)
                || previous.is_some_and(|(width, height): (u32, u32)| {
                    (width, height) == (1, 1)
                        || (mip.width, mip.height) != ((width / 2).max(1), (height / 2).max(1))
                })
            {
                return Err(invalid("texture level"));
            }
            let stored = mip.stored_length();
            if mip.lz4_length.is_some()
                && (!weapon
                    || texture.encoding != Encoding::Rgba8
                    || stored == 0
                    || stored >= mip.length)
            {
                return Err(invalid("compressed texture level"));
            }
            if let Some(base) = mip.xor_texture
                && (mip.lz4_length.is_none()
                    || base >= index
                    || model.textures[base].encoding != texture.encoding
                    || model.textures[base]
                        .mips
                        .get(level)
                        .is_none_or(|base| (base.width, base.height) != (mip.width, mip.height)))
            {
                return Err(invalid("sticker texture delta"));
            }
            MODEL.view(binary, mip.offset, stored)?;
            decoded_bytes += mip.length;
            if decoded_bytes > super::PLAYER_TEXTURE_MAX_BYTES {
                return Err(invalid("decoded texture bytes"));
            }
            previous = Some((mip.width, mip.height));
        }
    }
    let mut live_materials = BTreeSet::new();
    for slot in sticker_finish_masks {
        let descriptor = model.textures.get(slot.texture);
        let Some(mip) = descriptor.and_then(|texture| texture.mips.first()) else {
            return Err(invalid("sticker finish descriptor reference"));
        };
        if !weapon
            || slot.material >= model.materials.len()
            || !live_materials.insert(slot.material)
            || descriptor.is_none_or(|texture| {
                texture.encoding != Encoding::Rgba8 || texture.mips.len() != 1
            })
            || mip.width != 8
            || !(1..=10).contains(&mip.height)
            || mip.lz4_length.is_some()
        {
            return Err(invalid("sticker finish descriptor"));
        }
        let mut next_texture = slot.texture + 1;
        for row in MODEL
            .view(binary, mip.offset, mip.length)?
            .as_chunks::<32>()
            .0
        {
            let values = row.as_chunks::<4>().0;
            let types = match f32::from_le_bytes(values[0]) {
                0.0 => 2,
                1.0 => 3,
                _ => return Err(invalid("sticker finish type")),
            };
            if values
                .iter()
                .any(|&value| !f32::from_le_bytes(value).is_finite())
                || model
                    .textures
                    .get(next_texture..next_texture + types)
                    .is_none_or(|textures| {
                        textures
                            .iter()
                            .any(|texture| texture.encoding != Encoding::Rgba8)
                    })
            {
                return Err(invalid("sticker finish texture"));
            }
            next_texture += types;
        }
    }
    for material in &model.materials {
        let texture = material
            .texture
            .map(|index| {
                model
                    .textures
                    .get(index)
                    .ok_or_else(|| invalid("texture reference"))
            })
            .transpose()?;
        if texture.is_some_and(|texture| !texture.encoding.is_colour()) {
            return Err(invalid("colour texture encoding"));
        }
        for (index, extra_encoding) in [
            (
                material.surface.normal,
                (!material.surface.normal_roughness_in_blue).then_some(Encoding::Bc5),
            ),
            (material.surface.roughness_metalness, Some(Encoding::Bc5)),
            (material.surface.occlusion, Some(Encoding::R8)),
            (material.surface.anisotropic_gloss, Some(Encoding::Bc5)),
            (material.surface.skin_scattering.map(|skin| skin.mask), None),
            (
                material
                    .surface
                    .skin_scattering
                    .map(|skin| skin.diffuse_falloff),
                None,
            ),
        ] {
            if let Some(index) = index
                && model
                    .textures
                    .get(index)
                    .is_none_or(|t| !(t.encoding.is_colour() || Some(t.encoding) == extra_encoding))
            {
                return Err(invalid("surface texture reference or encoding"));
            }
        }
        if let Some(skin) = material.surface.skin_scattering
            && (!skin.curvature_scale.is_finite()
                || skin.curvature_scale < 0.0
                || skin
                    .normal_softness
                    .iter()
                    .any(|value| !(0.0..=1.0).contains(value)))
        {
            return Err(invalid("skin scattering parameters"));
        }
        if let Some(pole) = material.surface.spherical_anisotropy
            && (material.surface.anisotropic_gloss.is_none()
                || pole.iter().any(|value| !value.is_finite()))
        {
            return Err(invalid("spherical anisotropy"));
        }
        if !material
            .surface
            .metalness_range
            .iter()
            .all(|value| (0.0..=1.0).contains(value))
        {
            return Err(invalid("metalness range"));
        }
        if let Some(occlusion) = material.surface.occlusion
            && material.surface.roughness_metalness == Some(occlusion)
            && model.textures[occlusion].encoding != Encoding::Rgba8
        {
            return Err(invalid("packed surface encoding"));
        }
        if material.label.is_some() && material.texture.is_none() {
            return Err(MODEL.invalid("label material has no colour texture"));
        }
        if material.surface.normal_roughness_in_blue
            && (material.surface.normal.is_none() || material.surface.roughness_metalness.is_some())
        {
            return Err(invalid("packed normal roughness"));
        }
        if !material.surface.metalness_transition_bias.is_finite()
            || material.surface.metalness_transition_bias < 0.0
        {
            return Err(invalid("metalness transition bias"));
        }
        if material.metal == Metal::Alpha
            && texture.is_none_or(|texture| {
                texture.encoding != Encoding::Rgba8
                    && !(material.surface.normal_roughness_in_blue
                        && matches!(texture.encoding, Encoding::Bc3 | Encoding::Bc7))
            })
        {
            return Err(invalid("metalness without colour alpha"));
        }
        if material
            .tint
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
            || !(0.0..=1.0).contains(&material.alpha_cutoff)
            || (material.additive && material.alpha != Alpha::Blend)
        {
            return Err(invalid("material"));
        }
        if material
            .sheen
            .is_some_and(|sheen| sheen.iter().any(|value| !value.is_finite() || *value < 0.0))
        {
            return Err(invalid("sheen"));
        }
        if let Some(opacity) = material.opacity {
            let value = match opacity {
                Opacity::Constant { value } => value,
                Opacity::IronsightPower { exponent } => exponent,
                Opacity::IronsightScale { scale } => scale,
            };
            if material.alpha != Alpha::Blend || !value.is_finite() || value < 0.0 {
                return Err(invalid("opacity"));
            }
        }
        if let Some(eyes) = material.eyes
            && (model
                .textures
                .get(eyes.albedo)
                .is_none_or(|t| !t.encoding.is_colour())
                || model
                    .textures
                    .get(eyes.mask)
                    .is_none_or(|t| t.encoding == Encoding::R8)
                || [
                    eyes.radius,
                    eyes.iris_size,
                    eyes.pupil_size,
                    eyes.saturation,
                ]
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
                || !eyes.hue_shift.is_finite()
                || eyes.walleye.iter().any(|value| !value.is_finite()))
        {
            return Err(invalid("eye material"));
        }
        if let Some(contrast) = material.distance_contrast
            && std::iter::once(contrast.exposure)
                .chain(contrast.average_albedo)
                .any(|value| !value.is_finite() || value < 0.0)
        {
            return Err(invalid("distance contrast"));
        }
    }
    for draw in &model.draws {
        let fits = draw
            .first
            .checked_add(draw.count)
            .is_some_and(|end| end <= count);
        if !fits
            || draw.count == 0
            || !draw.first.is_multiple_of(3)
            || !draw.count.is_multiple_of(3)
            || draw.material >= model.materials.len()
        {
            return Err(invalid("draw"));
        }
    }
    let attach_holds = model
        .attach
        .is_none_or(|matrix| matrix.iter().all(|value| value.is_finite()));
    if model.attach.is_some() != weapon || !attach_holds || model.draws.is_empty() {
        return Err(invalid("attachment"));
    }
    Ok((model, binary))
}
