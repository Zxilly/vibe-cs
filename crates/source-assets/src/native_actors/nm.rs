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

use super::types::NativeClipEvent;
use crate::{Kv3Value, Resource, Result, SourceAssetError, decode_kv3, map_render::pose::Motion};
pub(super) mod transitions;

/// Authored transitions of `animation/graphs/worldmodel/worldmodel.vnmgraph_c`.
pub(super) fn read_world_graph(source: &super::Source) -> Result<transitions::GraphTransitions> {
    transitions::read_graph(&data(&source.read(transitions::WORLD_GRAPH)?)?)
}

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
    pub(crate) events: Vec<NativeClipEvent>,
}

fn read_clip_event(value: &Kv3Value) -> Result<NativeClipEvent> {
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
    let event = NativeClipEvent {
        class,
        name,
        start,
        duration,
        strings,
    };
    if !clip_event_valid(&event) {
        return Err(invalid("event timing or payload"));
    }
    Ok(event)
}

fn clip_event_valid(event: &NativeClipEvent) -> bool {
    (0.0..=1.0).contains(&event.start)
        && (0.0..=1.0).contains(&event.duration)
        && event.start + event.duration <= 1.000_01
        && !event.class.is_empty()
        && event.class.len() <= 128
        && !event.name.is_empty()
        && event.name.len() <= 1024
        && event.strings.len() <= 64
        && event
            .strings
            .iter()
            .all(|(key, value)| !key.is_empty() && key.len() <= 128 && value.len() <= 1024)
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

/// The smallest three components in 15 bits each over `[-1/sqrt 2, 1/sqrt 2]`,
/// the largest left out; bit 15 of the first two words says which one it was
/// (`x, y, z, w` for 0 to 3). The third word is also a 15-bit value: across all
/// 2841 `vnmclip_c` in CS2 `pak01_dir.vpk` (10,413,416 animated rotations) its
/// bit 15 is never set, and only this 15-bit step keeps the rebuilt component
/// the largest (a 16-bit step breaks that for 777,719 of them).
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
            events: events.iter().map(read_clip_event).collect::<Result<_>>()?,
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
    fn decodes_real_cs2_clip_rotations() {
        // Frame 0 words from CS2 `vnmclip_c`, one for each largest slot `x, y, z, w`.
        let cases: [([u16; 3], [f32; 4]); 4] = [
            // chick_idle01 headTopFront_0, largest x
            (
                [3_895, 16_383, 16_384],
                [0.842_306, -0.539, -0.000_022, 0.000_022],
            ),
            // chick_idle01 eyeLidChick_R, largest y
            (
                [13_890, 49_149, 22_408],
                [-0.107_619, 0.959_588, -0.000_108, 0.260_016],
            ),
            // planted_walk_s2n_crossleg_knife leg_upper_L, largest z
            (
                [49_470, 13_486, 17_908],
                [0.013_746, -0.125_055, 0.989_87, 0.065_797],
            ),
            // draw_crouch_sawedoff finger_ring_meta_L, largest w
            (
                [49_144, 47_482, 16_081],
                [-0.000_324, -0.072_055, -0.013_056, 0.997_315],
            ),
        ];
        for (words, expected) in cases {
            let decoded = quaternion(words);
            for (got, want) in decoded.iter().zip(expected) {
                assert!((got - want).abs() < 1e-5, "{words:?}: {decoded:?}");
            }
            let norm = decoded.iter().map(|value| value * value).sum::<f32>();
            assert!((norm - 1.0).abs() < 1e-4);
            assert_eq!(words[2] & 0x8000, 0, "the third word is 15 bits");
        }
        // Three of them rest on the bone's bind rotation in its `vnmskel_c`.
        let binds: [([u16; 3], [f32; 4]); 3] = [
            ([3_895, 16_383, 16_384], [0.842_314, -0.538_987, 0.0, 0.0]),
            (
                [13_890, 49_149, 22_408],
                [-0.107_604, 0.959_587, -0.000_089, 0.260_027],
            ),
            (
                [49_144, 47_482, 16_081],
                [-0.000_305, -0.072_054, -0.013_037, 0.997_316],
            ),
        ];
        for (words, bind) in binds {
            let decoded = quaternion(words);
            for (got, want) in decoded.iter().zip(bind) {
                assert!((got - want).abs() < 1e-4, "{words:?}: {decoded:?}");
            }
        }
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
