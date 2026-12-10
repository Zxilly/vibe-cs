#![allow(
    dead_code,
    reason = "Animgraph2 clip/skeleton fields parsed verbatim from CS2 VPK"
)]

//! Animgraph2 skeletons (`vnmskel`) and clips (`vnmclip`): each frame of a
//! clip decoded to every bone's place relative to its parent.
//!
//! Decoding follows `ValveResourceFormat`
//! `ResourceTypes/ModelAnimation2/AnimationClip.cs` and
//! `Animation/Definitions/Skeleton.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Kv3Value, Resource, Result, SourceAssetError, decode_kv3, map_render::pose::Motion};

pub(super) const MAX_FRAMES: usize = 4096;
pub(super) const MAX_BONES: usize = 256;
pub(super) const MAX_SECONDARIES: usize = 16;
pub(super) const MAX_EVENTS: usize = 512;

fn invalid(message: impl std::fmt::Display) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: format!("animation: {message}"),
    }
}

fn data(bytes: &[u8]) -> Result<Kv3Value> {
    decode_kv3(Resource::parse(bytes)?.required(*b"DATA")?.data)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "stored as single precision"
)]
fn single(value: &Kv3Value) -> Result<f32> {
    Ok(value.float()? as f32)
}

/// An animation skeleton: bones parents first.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Skeleton {
    pub(crate) names: Vec<String>,
    pub(crate) parents: Vec<Option<usize>>,
    /// Relative to the parent.
    pub(crate) bind: Vec<Motion>,
    pub(crate) secondary_mounts: BTreeMap<String, String>,
}

impl Skeleton {
    pub(crate) fn read(bytes: &[u8]) -> Result<Self> {
        let data = data(bytes)?;
        let names = data
            .field("m_boneIDs")?
            .array()?
            .iter()
            .map(|name| name.string().map(str::to_owned))
            .collect::<Result<Vec<_>>>()?;
        let parents = data
            .field("m_parentIndices")?
            .array()?
            .iter()
            .enumerate()
            .map(|(bone, parent)| {
                let parent = usize::try_from(parent.integer()?).ok();
                match parent {
                    Some(parent) if parent >= bone => Err(invalid("bone before its parent")),
                    parent => Ok(parent),
                }
            })
            .collect::<Result<Vec<_>>>()?;
        // Translation, uniform scale, then the rotation `x, y, z, w`.
        let bind = data
            .field("m_parentSpaceReferencePose")?
            .array()?
            .iter()
            .map(|pose| {
                let [x, y, z, scale, qx, qy, qz, qw] = pose.vector::<8>()?;
                Ok(Motion {
                    rotation: [qx, qy, qz, qw],
                    translation: [x, y, z],
                    scale,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if names.is_empty() || parents.len() != names.len() || bind.len() != names.len() {
            return Err(invalid("skeleton columns of different lengths"));
        }
        Ok(Self {
            names,
            parents,
            bind,
            secondary_mounts: data
                .get("m_secondarySkeletons")
                .map(Kv3Value::array)
                .transpose()?
                .unwrap_or_default()
                .iter()
                .map(|entry| {
                    Ok((
                        entry.field("m_skeleton")?.string()?.to_owned(),
                        entry.field("m_attachToBoneID")?.string()?.to_owned(),
                    ))
                })
                .collect::<Result<_>>()?,
        })
    }

    pub(crate) fn bone(&self, name: &str) -> Option<usize> {
        self.names
            .iter()
            .position(|own| own.eq_ignore_ascii_case(name))
    }
}

/// A decoded clip.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Clip {
    /// The skeleton it animates, such as
    /// `animation/skeletons/characters/worldmodel.vnmskel`.
    pub(crate) skeleton: String,
    pub(crate) duration: f32,
    /// Its transforms are added to another pose's.
    pub(crate) additive: bool,
    /// Per frame, per bone of the skeleton.
    pub(crate) frames: Vec<Vec<Motion>>,
    pub(crate) secondary: Vec<Self>,
    pub(crate) events: Vec<ClipEvent>,
}

/// Authored normalized timing and the named fields of one `AnimGraph2` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClipEvent {
    pub(crate) class: String,
    pub(crate) name: String,
    pub(crate) start: f32,
    pub(crate) duration: f32,
    pub(crate) strings: BTreeMap<String, String>,
}

impl ClipEvent {
    fn read(value: &Kv3Value) -> Result<Self> {
        let class = value.field("_class")?.string()?.to_owned();
        let time = |field| single(value.field(field)?.field("m_flValue")?);
        let start = time("m_flStartTime")?;
        let duration = time("m_flDuration")?;
        let strings = value
            .object()?
            .iter()
            .filter_map(|(key, value)| {
                let text = value.string().ok()?;
                (key != "_class" && !text.is_empty()).then(|| (key.clone(), text.to_owned()))
            })
            .collect::<BTreeMap<_, _>>();
        let name = ["m_ID", "m_name", "m_hParticleSystem", "m_syncID"]
            .iter()
            .find_map(|&key| strings.get(key))
            .cloned()
            .unwrap_or_else(|| class.clone());
        let event = Self {
            class,
            name,
            start,
            duration,
            strings,
        };
        if !event.valid() {
            return Err(invalid("event timing or payload"));
        }
        Ok(event)
    }

    pub(super) fn valid(&self) -> bool {
        (0.0..=1.0).contains(&self.start)
            && (0.0..=1.0).contains(&self.duration)
            && self.start + self.duration <= 1.000_01
            && !self.class.is_empty()
            && self.class.len() <= 128
            && !self.name.is_empty()
            && self.name.len() <= 1024
            && self.strings.len() <= 64
            && self
                .strings
                .iter()
                .all(|(key, value)| !key.is_empty() && key.len() <= 128 && value.len() <= 1024)
    }
}

#[derive(Debug, Clone, Copy)]
struct Range {
    start: f32,
    length: f32,
}

impl Range {
    fn read(value: &Kv3Value) -> Result<Self> {
        Ok(Self {
            start: single(value.field("m_flRangeStart")?)?,
            length: single(value.field("m_flRangeLength")?)?,
        })
    }

    fn decode(self, unorm: u16) -> f32 {
        f32::from(unorm) / f32::from(u16::MAX) * self.length + self.start
    }
}

/// How one bone's track is stored.
#[derive(Debug, Clone, Copy)]
struct Track {
    translation: [Range; 3],
    scale: Range,
    constant_rotation: [f32; 4],
    rotation_static: bool,
    translation_static: bool,
    scale_static: bool,
}

impl Track {
    fn read(value: &Kv3Value) -> Result<Self> {
        Ok(Self {
            translation: [
                Range::read(value.field("m_translationRangeX")?)?,
                Range::read(value.field("m_translationRangeY")?)?,
                Range::read(value.field("m_translationRangeZ")?)?,
            ],
            scale: Range::read(value.field("m_scaleRange")?)?,
            constant_rotation: value.field("m_constantRotation")?.vector::<4>()?,
            rotation_static: value.field("m_bIsRotationStatic")?.boolean()?,
            translation_static: value.field("m_bIsTranslationStatic")?.boolean()?,
            scale_static: value.field("m_bIsScaleStatic")?.boolean()?,
        })
    }

    /// Words this track takes in each frame.
    fn words(self) -> usize {
        usize::from(!self.rotation_static) * 3
            + usize::from(!self.translation_static) * 3
            + usize::from(!self.scale_static)
    }

    /// One bone of a frame from its words.
    fn decode(self, words: &[u16]) -> Motion {
        let mut words = words.iter().copied();
        let mut next = || words.next().expect("the frame holds the track's words");
        let rotation = if self.rotation_static {
            self.constant_rotation
        } else {
            quaternion([next(), next(), next()])
        };
        let start = self.translation.map(|range| range.start);
        let translation = if self.translation_static {
            start
        } else {
            let [x, y, z] = self.translation;
            [x.decode(next()), y.decode(next()), z.decode(next())]
        };
        let scale = if self.scale_static {
            self.scale.start
        } else {
            self.scale.decode(next())
        };
        Motion {
            rotation,
            translation,
            scale,
        }
    }
}

/// The smallest three components in 15 bits each over `±1/√2`, the largest
/// left out; bit 15 of the first two words says which one it was. The third
/// word is used whole, as the game reads it.
fn quaternion(data: [u16; 3]) -> [f32; 4] {
    let low = -std::f32::consts::FRAC_1_SQRT_2;
    let step = (2.0 * std::f32::consts::FRAC_1_SQRT_2) / f32::from(0x7fff_u16);
    let [a, b, c] = [data[0] & 0x7fff, data[1] & 0x7fff, data[2]]
        .map(|word| f32::from(word).mul_add(step, low));
    let w = (1.0 - (a * a + b * b + c * c)).max(0.0).sqrt();
    let largest = ((data[0] >> 14) & 2) | (data[1] >> 15);
    match largest {
        0 => [w, a, b, c],
        1 => [a, w, b, c],
        2 => [a, b, w, c],
        _ => [a, b, c, w],
    }
}

impl Clip {
    pub(crate) fn read(bytes: &[u8]) -> Result<Self> {
        Self::read_track(&data(bytes)?, 0, &mut 0)
    }

    fn read_track(data: &Kv3Value, depth: usize, samples: &mut usize) -> Result<Self> {
        let count = data.field("m_nNumFrames")?.index()?;
        let tracks = data.field("m_trackCompressionSettings")?.array()?;
        if depth > 4
            || count == 0
            || count > MAX_FRAMES
            || tracks.is_empty()
            || tracks.len() > MAX_BONES
        {
            return Err(invalid("pose track dimensions"));
        }
        *samples += count * tracks.len();
        if *samples > 2_000_000 {
            return Err(invalid("pose sample budget"));
        }
        let duration = single(data.field("m_flDuration")?)?;
        if !duration.is_finite() || duration < 0.0 || (count > 1 && duration == 0.0) {
            return Err(invalid("clip duration"));
        }
        let tracks = tracks.iter().map(Track::read).collect::<Result<Vec<_>>>()?;
        let words = match data.field("m_compressedPoseData")? {
            Kv3Value::Blob(bytes) => bytes.clone(),
            other => other
                .array()?
                .iter()
                .map(|byte| u8::try_from(byte.unsigned()?).map_err(|_| invalid("pose byte")))
                .collect::<Result<_>>()?,
        };
        let (words, remainder) = words.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(invalid("partial pose word"));
        }
        let words = words
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        let offsets = data
            .field("m_compressedPoseOffsets")?
            .array()?
            .iter()
            .map(Kv3Value::index)
            .collect::<Result<Vec<_>>>()?;
        if offsets.len() != count {
            return Err(invalid("frame count"));
        }
        let per_frame = tracks.iter().map(|track| track.words()).sum::<usize>();
        let frames = offsets
            .iter()
            .map(|&offset| {
                let mut words = offset
                    .checked_add(per_frame)
                    .and_then(|end| words.get(offset..end))
                    .ok_or_else(|| invalid("frame outside the pose data"))?;
                Ok(tracks
                    .iter()
                    .map(|track| {
                        let (own, rest) = words.split_at(track.words());
                        words = rest;
                        track.decode(own)
                    })
                    .collect())
            })
            .collect::<Result<Vec<_>>>()?;
        let secondaries = data
            .get("m_secondaryAnimations")
            .map(Kv3Value::array)
            .transpose()?
            .unwrap_or_default();
        let events = data
            .get("m_events")
            .map(Kv3Value::array)
            .transpose()?
            .unwrap_or_default();
        if secondaries.len() > MAX_SECONDARIES || events.len() > MAX_EVENTS {
            return Err(invalid("too many secondary tracks or events"));
        }
        Ok(Self {
            skeleton: data.field("m_skeleton")?.string()?.to_owned(),
            duration,
            additive: data.field("m_bIsAdditive")?.boolean()?,
            frames,
            secondary: secondaries
                .iter()
                .map(|track| Self::read_track(track, depth + 1, samples))
                .collect::<Result<_>>()?,
            events: events.iter().map(ClipEvent::read).collect::<Result<_>>()?,
        })
    }
}

#[cfg(test)]
/// An additive frame over a base pose, bone by bone (`ComposeAdditiveOverBindPose`
/// of `AnimationBase.cs`, with the base in place of the bind pose).
pub(crate) fn add(base: &[Motion], delta: &[Motion]) -> Vec<Motion> {
    base.iter()
        .zip(delta)
        .map(|(base, delta)| Motion {
            rotation: crate::map_render::pose::product(base.rotation, delta.rotation),
            translation: std::array::from_fn(|axis| {
                base.translation[axis] + delta.translation[axis]
            }),
            scale: base.scale + delta.scale,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_smallest_three() {
        // Identity: the three smallest are zero (mid range), w is the largest.
        let zero = 0x3fff;
        let [x, y, z, w] = quaternion([zero | 0x8000, zero | 0x8000, zero]);
        assert!(x.abs() < 1e-4 && y.abs() < 1e-4 && z.abs() < 1e-4 && (w - 1.0).abs() < 1e-4);
        // Largest index 0 puts the reconstructed component first.
        let [w0, ..] = quaternion([zero, zero, zero]);
        assert!((w0 - 1.0).abs() < 1e-4);
    }

    #[test]
    fn adds_a_delta_to_a_base() {
        let base = Motion {
            rotation: [
                0.0,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                std::f32::consts::FRAC_1_SQRT_2,
            ],
            translation: [1.0, 2.0, 3.0],
            scale: 1.0,
        };
        let delta = Motion {
            rotation: [0.0, 0.0, 0.0, 1.0],
            translation: [0.5, 0.0, -1.0],
            scale: 0.0,
        };
        let [sum] = add(&[base], &[delta])[..] else {
            panic!("one bone");
        };
        assert_eq!(sum.translation, [1.5, 2.0, 2.0]);
        assert_eq!((sum.rotation, sum.scale), (base.rotation, 1.0));
    }
}
