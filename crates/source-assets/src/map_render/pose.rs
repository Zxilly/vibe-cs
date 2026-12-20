//! The pose an entity's spawn animation puts a model in. A model is authored in
//! the modelling tool's frame, which can differ from how the game shows it:
//! some doors stand a quarter turn off until posed.
//!
//! Follows `ValveResourceFormat` `Skeleton.cs`, `AnimationSegmentTable.cs`,
//! `AnimationDataChannel.cs`, `SegmentHelpers.cs` and the segment decoders,
//! revision de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Only frame 0 is read. Static map props use one movement for the mesh.
//! Weapon sequences such as `thrown` retain each bone's own transformation.
use super::{Transform, invalid, items, text};
use crate::{Kv3Value, Resource, Result, bc6h::half_to_f32, decode_kv3};

/// Bones may lie this far apart, in units, and still count as moving alike.
const SPREAD: f32 = 0.25;
/// Where the movements of two bones are compared: the origin and a step along
/// each axis, so that rotations show.
const PROBES: [[f32; 3]; 4] = [
    [0.0, 0.0, 0.0],
    [32.0, 0.0, 0.0],
    [0.0, 32.0, 0.0],
    [0.0, 0.0, 32.0],
];

/// A model's skeleton and animations, kept to pose it once an entity says how.
#[derive(Debug)]
pub(super) struct Rig {
    bones: Vec<Bone>,
    animations: Kv3Value,
    key: Kv3Value,
}

/// One bone of a skeleton.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bone {
    pub(crate) name: String,
    /// An earlier bone.
    pub(crate) parent: Option<usize>,
    /// Relative to the parent.
    pub(crate) bind: Motion,
}

/// A rotation (`x, y, z, w`), a uniform scale and a translation, applied in the
/// order scale, rotation, translation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Motion {
    pub(crate) rotation: [f32; 4],
    pub(crate) translation: [f32; 3],
    pub(crate) scale: f32,
}

/// What an animation does to the skinned vertices of a model.
#[derive(Debug, PartialEq)]
pub(super) enum Pose {
    /// The model has no animation of that name.
    Missing,
    /// Every bone moves alike.
    Moved(Transform),
    /// It cannot be read, or its bones go different ways.
    Unreadable,
}

impl Rig {
    /// `None` when the model has no animations of its own, or no skeleton that
    /// can be read.
    pub(super) fn read(data: &Kv3Value, resource: &Resource<'_>) -> Option<Self> {
        let block = |kind: &[u8; 4]| {
            let block = resource.unique(*kind).ok().flatten()?;
            decode_kv3(block.data).ok()
        };
        let animations = block(b"ANIM")?;
        let key = block(b"AGRP")?.get("m_decodeKey")?.clone();
        Self::new(data, animations, key).ok()
    }

    pub(super) fn new(data: &Kv3Value, animations: Kv3Value, key: Kv3Value) -> Result<Self> {
        Ok(Self {
            bones: model_bones(data)?,
            animations,
            key,
        })
    }

    fn animation(&self, name: &str) -> Option<&Kv3Value> {
        items(&self.animations, "m_animArray")
            .ok()?
            .iter()
            .find(|animation| {
                text(animation, "m_name").is_ok_and(|own| own.eq_ignore_ascii_case(name))
            })
    }

    /// How frame 0 of the animation called `name` moves the vertices from where
    /// the model stores them.
    pub(super) fn pose(&self, name: &str) -> Pose {
        let Some(animation) = self.animation(name) else {
            return Pose::Missing;
        };
        self.delta(animation)
            .ok()
            .flatten()
            .map_or(Pose::Unreadable, Pose::Moved)
    }

    /// The movement shared by every bone, `None` when there is none.
    fn delta(&self, animation: &Kv3Value) -> Result<Option<Transform>> {
        let bind = self.global(&self.bones.iter().map(|bone| bone.bind).collect::<Vec<_>>());
        let posed = self.global(&self.first_frame(animation)?);
        let mut deltas = posed
            .iter()
            .zip(&bind)
            .map(|(posed, bind)| posed.after(bind.inverse()));
        let Some(first) = deltas.next() else {
            return Ok(None);
        };
        let alike = deltas.all(|delta| {
            PROBES.into_iter().all(|probe| {
                let (a, b) = (first.apply(probe), delta.apply(probe));
                (0..3).all(|axis| (a[axis] - b[axis]).abs() <= SPREAD)
            })
        });
        if !alike {
            return Ok(None);
        }
        Ok(Some(first.matrix()?))
    }

    /// Each bone's place relative to its parent at frame 0. Bones the animation
    /// says nothing about keep their bind pose.
    fn first_frame(&self, animation: &Kv3Value) -> Result<Vec<Motion>> {
        let decoders = self.animations.field("m_decoderArray")?.array()?;
        let segments = self.animations.field("m_segmentArray")?.array()?;
        let channels = self.key.field("m_dataChannelArray")?.array()?;
        let mut local = self.bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
        let blocks = animation
            .field("m_pData")?
            .field("m_frameblockArray")?
            .array()?;
        for block in blocks {
            if block.field("m_nStartFrame")?.integer()? != 0 {
                continue;
            }
            for segment in block.field("m_segmentIndexArray")?.array()? {
                let segment = segments
                    .get(segment.index()?)
                    .ok_or_else(|| invalid("animation segment index"))?;
                let channel = channels
                    .get(segment.field("m_nLocalChannel")?.index()?)
                    .ok_or_else(|| invalid("animation channel index"))?;
                if text(channel, "m_szChannelClass")? != "BoneChannel" {
                    continue;
                }
                self.segment(
                    &container(segment.field("m_container")?)?,
                    decoders,
                    channel,
                    &mut local,
                )?;
            }
        }
        Ok(local)
    }

    /// One segment: `i16 decoder, cardinality, n, length`, then `n` element
    /// numbers, then the values, frame after frame.
    fn segment(
        &self,
        bytes: &[u8],
        decoders: &[Kv3Value],
        channel: &Kv3Value,
        local: &mut [Motion],
    ) -> Result<()> {
        let short = |at: usize| -> Result<usize> {
            let pair = bytes
                .get(at..at + 2)
                .ok_or_else(|| invalid("short animation segment"))?;
            usize::try_from(i16::from_le_bytes([pair[0], pair[1]]))
                .map_err(|_| invalid("negative animation segment value"))
        };
        let decoder = decoders
            .get(short(0)?)
            .ok_or_else(|| invalid("animation decoder index"))?
            .field("m_szName")?
            .string()?;
        let count = short(4)?;
        let values = bytes
            .get(8 + count * 2..)
            .ok_or_else(|| invalid("short animation segment"))?;
        let variable = text(channel, "m_szVariableName")?;
        let indices = channel.field("m_nElementIndexArray")?.array()?;
        let names = channel.field("m_szElementNameArray")?.array()?;
        for ordinal in 0..count {
            let element = short(8 + ordinal * 2)? as u64;
            let mut bone = None;
            for (index, name) in indices.iter().zip(names) {
                if index.unsigned()? == element {
                    let name = name.string()?;
                    bone = self
                        .bones
                        .iter()
                        .position(|bone| bone.name.eq_ignore_ascii_case(name));
                    break;
                }
            }
            let Some(bone) = bone else {
                continue;
            };
            let motion = &mut local[bone];
            match (decoder, variable) {
                ("CCompressedStaticQuaternion" | "CCompressedAnimQuaternion", "Angle") => {
                    motion.rotation = quaternion(read(values, ordinal * 6)?);
                }
                ("CCompressedFullQuaternion", "Angle") => {
                    motion.rotation = floats(values, ordinal * 16)?;
                }
                ("CCompressedStaticVector3" | "CCompressedAnimVector3", "Position") => {
                    motion.translation = halves(values, ordinal * 6)?;
                }
                ("CCompressedStaticFullVector3" | "CCompressedFullVector3", "Position") => {
                    motion.translation = floats(values, ordinal * 12)?;
                }
                ("CCompressedDeltaVector3", "Position") => {
                    // The bases of all elements, then their deltas per frame.
                    let base: [f32; 3] = floats(values, ordinal * 12)?;
                    let delta = halves(values, count * 12 + ordinal * 6)?;
                    motion.translation = std::array::from_fn(|axis| base[axis] + delta[axis]);
                }
                ("CCompressedStaticFloat" | "CCompressedFullFloat", "Scale") => {
                    [motion.scale] = floats(values, ordinal * 4)?;
                }
                _ => return Err(invalid(format!("{decoder} of {variable} is not read"))),
            }
        }
        Ok(())
    }

    /// Places relative to the parents to places in the model.
    fn global(&self, local: &[Motion]) -> Vec<Motion> {
        world(self.bones.iter().map(|bone| bone.parent), local)
    }
}

impl super::model::Model {
    /// Model-space matrices for the first frame of an embedded sequence,
    /// in skeleton order. An absent sequence leaves the bind pose in use.
    pub(crate) fn first_frame_bones(&self, name: &str) -> Result<Vec<[[f32; 4]; 3]>> {
        let Some(rig) = &self.rig else {
            return Ok(Vec::new());
        };
        let Some(animation) = rig.animation(name) else {
            return Ok(Vec::new());
        };
        rig.global(&rig.first_frame(animation)?)
            .into_iter()
            .map(|bone| bone.matrix().map(|m| m.0))
            .collect()
    }
}

/// A model's own skeleton (`m_modelSkeleton` of its `DATA`), parents first.
pub(crate) fn model_bones(data: &Kv3Value) -> Result<Vec<Bone>> {
    let skeleton = data.field("m_modelSkeleton")?;
    let names = skeleton.field("m_boneName")?.array()?;
    let column = |name: &str| -> Result<&[Kv3Value]> {
        let values = skeleton.field(name)?.array()?;
        (values.len() == names.len())
            .then_some(values)
            .ok_or_else(|| invalid("skeleton columns of different lengths"))
    };
    let parents = column("m_nParent")?;
    let positions = column("m_bonePosParent")?;
    let rotations = column("m_boneRotParent")?;
    let scales = column("m_boneScaleParent")?;
    (0..names.len())
        .map(|bone| {
            let parent = usize::try_from(parents[bone].integer()?).ok();
            if parent.is_some_and(|parent| parent >= bone) {
                return Err(invalid("bone before its parent"));
            }
            #[allow(clippy::cast_possible_truncation, reason = "a bone scale")]
            let scale = scales[bone].float()? as f32;
            Ok(Bone {
                name: names[bone].string()?.to_owned(),
                parent,
                bind: Motion {
                    rotation: rotations[bone].vector::<4>()?,
                    translation: positions[bone].vector::<3>()?,
                    scale,
                },
            })
        })
        .collect()
}

/// Each bone's place in the model from its place relative to its parent.
pub(crate) fn world(
    parents: impl IntoIterator<Item = Option<usize>>,
    local: &[Motion],
) -> Vec<Motion> {
    let mut global = local.to_vec();
    for (own, parent) in parents.into_iter().enumerate() {
        if let Some(parent) = parent {
            global[own] = global[parent].after(local[own]);
        }
    }
    global
}

/// A segment's bytes, stored as a blob or as a list of numbers.
fn container(value: &Kv3Value) -> Result<Vec<u8>> {
    match value {
        Kv3Value::Blob(bytes) => Ok(bytes.clone()),
        other => other
            .array()?
            .iter()
            .map(|byte| u8::try_from(byte.unsigned()?).map_err(|_| invalid("segment byte")))
            .collect(),
    }
}

fn read<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N]> {
    bytes
        .get(at..)
        .and_then(|tail| tail.first_chunk::<N>())
        .copied()
        .ok_or_else(|| invalid("short animation segment"))
}

fn floats<const N: usize>(bytes: &[u8], at: usize) -> Result<[f32; N]> {
    let mut values = [0.0; N];
    for (value, offset) in values.iter_mut().zip((at..).step_by(4)) {
        *value = f32::from_le_bytes(read(bytes, offset)?);
    }
    Ok(values)
}

fn halves(bytes: &[u8], at: usize) -> Result<[f32; 3]> {
    let mut values = [0.0; 3];
    for (value, offset) in values.iter_mut().zip((at..).step_by(2)) {
        *value = half_to_f32(u16::from_le_bytes(read(bytes, offset)?));
    }
    Ok(values)
}

/// A rotation packed into 48 bits: three components of 14 bits, each with a
/// range flag and a sign. The largest component is left out, and the signs of
/// the first two words say which one it was.
fn quaternion(bytes: [u8; 6]) -> [f32; 4] {
    const SCALE: f32 = std::f32::consts::FRAC_1_SQRT_2 / 16_384.0;
    let words: [u16; 3] =
        std::array::from_fn(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]));
    let [x, y, z] = words.map(|word| {
        let value = f32::from(word & 0x3fff);
        SCALE
            * if word & 0x4000 == 0 {
                value - 16_384.0
            } else {
                value
            }
    });
    let mut w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
    if words[2] & 0x8000 != 0 {
        w = -w;
    }
    match (words[0] & 0x8000 != 0, words[1] & 0x8000 != 0) {
        (true, true) => [y, z, w, x],
        (true, false) => [z, w, x, y],
        (false, true) => [w, x, y, z],
        (false, false) => [x, y, z, w],
    }
}

/// The rotation `a` after `b`.
pub(crate) fn product([ax, ay, az, aw]: [f32; 4], [bx, by, bz, bw]: [f32; 4]) -> [f32; 4] {
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

#[allow(clippy::many_single_char_names, reason = "quaternion and vector terms")]
fn rotate(rotation: [f32; 4], [x, y, z]: [f32; 3]) -> [f32; 3] {
    let [a, b, c, w] = rotation;
    let [x, y, z, _] = product(product(rotation, [x, y, z, 0.0]), [-a, -b, -c, w]);
    [x, y, z]
}

impl Motion {
    #[allow(dead_code, reason = "identity bone transform")]
    pub(crate) const IDENTITY: Self = Self {
        rotation: [0.0, 0.0, 0.0, 1.0],
        translation: [0.0; 3],
        scale: 1.0,
    };

    pub(crate) fn apply(self, point: [f32; 3]) -> [f32; 3] {
        let turned = rotate(self.rotation, point.map(|value| value * self.scale));
        std::array::from_fn(|axis| turned[axis] + self.translation[axis])
    }

    /// `inner` first, then `self`.
    pub(crate) fn after(self, inner: Self) -> Self {
        Self {
            rotation: product(self.rotation, inner.rotation),
            translation: self.apply(inner.translation),
            scale: self.scale * inner.scale,
        }
    }

    pub(crate) fn inverse(self) -> Self {
        let [x, y, z, w] = self.rotation;
        let rotation = [-x, -y, -z, w];
        let translation = rotate(rotation, self.translation).map(|value| -value / self.scale);
        Self {
            rotation,
            translation,
            scale: 1.0 / self.scale,
        }
    }

    fn matrix(self) -> Result<Transform> {
        Transform(self.rows()).finite()
    }

    /// Three rows of a matrix that applies it to a column vector.
    pub(crate) fn rows(self) -> [[f32; 4]; 3] {
        let columns = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .map(|axis| rotate(self.rotation, axis).map(|value| value * self.scale));
        std::array::from_fn(|row| {
            [
                columns[0][row],
                columns[1][row],
                columns[2][row],
                self.translation[row],
            ]
        })
    }
}

#[cfg(test)]
pub(super) mod tests;
