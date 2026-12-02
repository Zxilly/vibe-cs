//! The two player asset kinds, each in the shared
//! [container](crate::container). Every number in the binary section is a
//! little endian `f32` unless a member says otherwise. Positions are Source
//! units with Z up; a quaternion is `x, y, z, w`.
//!
//! **`VPKT` v2, the player kit.** One per installation.
//! - `skeleton`: the animation skeleton (`worldmodel.vnmskel`).
//! - `clips`: per pose class (`rifle`, `pistol`, `knife`) the `idle` and
//!   `idleCrouch` stances and the `run`, `walk` and `crouch` gaits in eight
//!   directions (`n`, `ne`, ... `nw`, relative to where the player faces). Each
//!   has its frame count, duration, frames per second and, for a gait, the
//!   speed in units per second of a foot planted on the ground.
//!   A gait loops over `duration`: its last frame repeats its first.
//! - `deltas`: per weapon animation folder, one additive frame to add to the
//!   class's standing and one to its crouched pose:
//!   `t = base.t + delta.t`, `q = base.q * delta.q`, `s = base.s + delta.s`.
//! - `actionClips`: native additive firing poses and full reload poses, with
//!   the clip duration and frame rate.
//! - `weapons`: per item definition index, the pose class, the optional
//!   delta and action clip names, and the model the weapon artifact is built
//!   from.
//!
//! A pose holds `frames x bones` transforms relative to the parent bone as
//! three views: translations (3 floats each), rotations (4) and scales (1),
//! frame after frame.
//!
//! **`VSKM` v4, a skinned model**: an agent, or a weapon. One vertex list,
//! one index list, and draws over ranges of it.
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
//!   `alpha` when the texture's alpha is metalness. Grenade bodies carry linear
//!   `HemiOct` `normal` (RG), `roughnessMetalness` (RG), `metalnessRange`,
//!   `metalnessTransitionBias` and `occlusion` (R), sampled on the mesh UV.
//!   Glass with `normalRoughnessInBlue` reads roughness from the normal map's B.
//! - `textures`: the map scene's mip layout. A two-channel normal or
//!   roughness/metalness texture may retain its native BC5 blocks.
//! - `attach`: on a weapon, the inverse of the bind world matrix of its root
//!   bone `weapon`, column major, so that
//!   `weaponToPlayer = world(player bone 'wpn') x attach`; `null` on an agent.
use serde::{Deserialize, Serialize};

use super::PLAYER_ASSET_MAX_BYTES;
use crate::{
    Result,
    container::{Encoding, Format, Texture},
};

pub(super) const KIT: Format = Format {
    magic: *b"VPKT",
    version: 2,
    limit: PLAYER_ASSET_MAX_BYTES,
    label: "player kit",
    bytes_label: "player kit bytes",
};

pub(super) const MODEL: Format = Format {
    magic: *b"VSKM",
    version: 4,
    limit: PLAYER_ASSET_MAX_BYTES,
    label: "player model",
    bytes_label: "player model bytes",
};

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
    pub(super) frames: usize,
    pub(super) duration: f32,
    pub(super) fps: f32,
    pub(super) additive: bool,
    pub(super) pose: Pose,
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
    /// The model, whose `body_hd` and `body_legacy` mesh groups are the bodies.
    pub(crate) model: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Kit {
    pub(super) skeleton: Skeleton,
    pub(super) clips: Vec<Clip>,
    pub(super) deltas: Vec<Delta>,
    pub(super) action_clips: Vec<ActionClip>,
    pub(super) weapons: Vec<Weapon>,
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
pub(super) struct SurfaceMaps {
    pub(super) normal: Option<usize>,
    pub(super) normal_roughness_in_blue: bool,
    pub(super) roughness_metalness: Option<usize>,
    pub(super) occlusion: Option<usize>,
    pub(super) metalness_range: [f32; 2],
    pub(super) metalness_transition_bias: f32,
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
    pub(super) alpha: Alpha,
    /// What `test` compares alpha with; one half for the other modes.
    pub(super) alpha_cutoff: f32,
    /// A `blend` that adds its colour, scaled by alpha.
    pub(super) additive: bool,
    pub(super) two_sided: bool,
    pub(super) metal: Metal,
    pub(super) label: Option<Label>,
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
    pub(super) textures: Vec<Texture>,
    pub(super) attach: Option<[f32; 16]>,
}

/// Index 65535 restarts a primitive in WebGL2, so 16-bit indices name fewer.
pub(super) const MAX_SHORT_VERTICES: usize = 65_535;
/// Joints are bytes.
const MAX_BONES: usize = 256;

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
    if count == 0 || count > MAX_BONES || skeleton.parents.len() != count || !ordered {
        return Err(format.invalid("skeleton"));
    }
    check_pose(binary, format, skeleton.bind, count)
}

/// The manifest and binary section of a kit whose views and references hold.
pub(super) fn parse_kit(bytes: &[u8]) -> Result<(Kit, &[u8])> {
    let (kit, binary): (Kit, _) = KIT.open(bytes)?;
    check_skeleton(binary, &KIT, &kit.skeleton)?;
    let bones = kit.skeleton.bones.len();
    for clip in &kit.clips {
        let stance = !Motion::GAITS.contains(&clip.motion);
        let numbers = [clip.duration, clip.fps, clip.speed.unwrap_or(0.0)];
        if clip.frames == 0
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
    let mut actions = std::collections::BTreeMap::new();
    for clip in &kit.action_clips {
        let invalid = || KIT.invalid(format!("action clip {}", clip.name));
        if clip.name.is_empty()
            || clip.frames < 2
            || !clip.duration.is_finite()
            || clip.duration <= 0.0
            || !clip.fps.is_finite()
            || clip.fps <= 0.0
            || actions.insert(clip.name.as_str(), clip.additive).is_some()
        {
            return Err(invalid());
        }
        let transforms = clip.frames.checked_mul(bones).ok_or_else(invalid)?;
        check_pose(binary, &KIT, clip.pose, transforms)?;
    }
    let action_is = |name: &str, additive: bool| actions.get(name) == Some(&additive);
    let posed = |class: PoseClass, motion: Motion| {
        kit.clips
            .iter()
            .any(|clip| clip.class == class && clip.motion == motion)
    };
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
        if !delta_known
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
pub(super) fn parse_model(bytes: &[u8], weapon: bool) -> Result<(SkinnedModel, &[u8])> {
    let (model, binary): (SkinnedModel, _) = MODEL.open(bytes)?;
    let invalid = |what: &str| MODEL.invalid(what);
    check_skeleton(binary, &MODEL, &model.skeleton)?;
    let bones = model.skeleton.bones.len();
    MODEL.view(binary, model.inverse_binds, bones * 64)?;
    let vertices = model.vertex_count;
    if vertices == 0 {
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
    let indices = MODEL.view(binary, offset, count * width)?;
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

    for texture in &model.textures {
        if texture.mips.is_empty()
            || !(texture.encoding.is_colour()
                || matches!(texture.encoding, Encoding::R8 | Encoding::Bc5))
        {
            return Err(invalid("texture"));
        }
        for mip in &texture.mips {
            if mip.width == 0
                || mip.height == 0
                || mip.length != texture.encoding.level_bytes(mip.width, mip.height)
            {
                return Err(invalid("texture level"));
            }
            MODEL.view(binary, mip.offset, mip.length)?;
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
        if !material
            .surface
            .metalness_range
            .iter()
            .all(|value| (0.0..=1.0).contains(value))
        {
            return Err(invalid("metalness range"));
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
