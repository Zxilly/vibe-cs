//! Placement transforms and small KV3 value helpers for world assembly.
use crate::{Kv3Value, Result};

use super::{OVERLAY_FLAG, OVERLAY_NAME, invalid};

/// A row-major 3x4 placement applied to column vectors: `p' = R p + t`, with
/// the translation in the last element of each row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::map_render) struct Transform(pub(in crate::map_render) [[f32; 4]; 3]);

impl Transform {
    pub(in crate::map_render) const IDENTITY: Self = Self([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// Scene objects store three rows, aggregate fragments twelve flat numbers.
    pub(in crate::map_render) fn read(value: &Kv3Value) -> Result<Self> {
        let parts = value.array()?;
        let mut rows = [[0.0; 4]; 3];
        if parts.len() == 3 {
            for (row, part) in rows.iter_mut().zip(parts) {
                *row = part.vector::<4>()?;
            }
        } else {
            let flat = value.vector::<12>()?;
            rows.as_flattened_mut().copy_from_slice(&flat);
        }
        Self(rows).finite()
    }

    /// A clutter instance: uniform scale, then rotation, then position. The
    /// rotation is a quaternion packed into 32 bits, `x` in bits 0-10, `y` in
    /// 11-20, `z` in 21-30, each mapped from `0..=1` to `-1..=1`; `w` follows
    /// from unit length and is negative when bit 31 is set.
    #[allow(clippy::many_single_char_names, reason = "quaternion and matrix terms")]
    pub(in crate::map_render) fn instance(
        position: [f32; 3],
        packed: u32,
        scale: f32,
    ) -> Result<Self> {
        let part = |shift: u32, most: u16| {
            #[allow(clippy::cast_possible_truncation, reason = "masked to eleven bits")]
            let bits = ((packed >> shift) & u32::from(most)) as u16;
            f32::from(bits) * (2.0 / f32::from(most)) - 1.0
        };
        let (x, y, z) = (part(0, 0x7ff), part(11, 0x3ff), part(21, 0x3ff));
        let length = (x * x + y * y + z * z).min(0.999_999);
        let sign = if packed >> 31 == 0 { 1.0 } else { -1.0 };
        let w = sign * (1.0 - length).sqrt();
        let rotation = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - z * w),
                2.0 * (x * z + y * w),
            ],
            [
                2.0 * (x * y + z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - x * w),
            ],
            [
                2.0 * (x * z - y * w),
                2.0 * (y * z + x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ];
        Self(std::array::from_fn(|row| {
            let [a, b, c] = rotation[row].map(|value| value * scale);
            [a, b, c, position[row]]
        }))
        .finite()
    }

    pub(in crate::map_render) fn finite(self) -> Result<Self> {
        if self.0.iter().flatten().any(|element| !element.is_finite()) {
            return Err(invalid("non-finite placement transform"));
        }
        Ok(self)
    }

    pub(in crate::map_render) fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        self.0
            .map(|row| row[0] * point[0] + row[1] * point[1] + row[2] * point[2] + row[3])
    }

    /// Inverse transpose up to a positive scale, including mirrored placements.
    pub(in crate::map_render) fn normal_transform(&self, mirrored: bool) -> [[f32; 3]; 3] {
        let [a, b, c] = self.0;
        let cofactor = |x: [f32; 4], y: [f32; 4]| {
            [
                x[1] * y[2] - x[2] * y[1],
                x[2] * y[0] - x[0] * y[2],
                x[0] * y[1] - x[1] * y[0],
            ]
            .map(|value| if mirrored { -value } else { value })
        };
        [cofactor(b, c), cofactor(c, a), cofactor(a, b)]
    }

    /// An authored tangent through the linear part (a surface direction, unlike the
    /// normal), renormalised. A mirroring placement negates the bitangent sign so
    /// `cross(N, T) * w` (VRF `GetBitangent`) keeps following the mirrored V axis.
    pub(in crate::map_render) fn place_tangent(
        &self,
        tangent: [f32; 4],
        mirrored: bool,
    ) -> [f32; 4] {
        let turned: [f32; 3] = self
            .0
            .map(|row| row[0] * tangent[0] + row[1] * tangent[1] + row[2] * tangent[2]);
        let length = turned.iter().map(|value| value * value).sum::<f32>().sqrt();
        if length <= 0.0 || !length.is_finite() {
            return [0.0; 4];
        }
        let sign = if mirrored { -tangent[3] } else { tangent[3] };
        [
            turned[0] / length,
            turned[1] / length,
            turned[2] / length,
            sign,
        ]
    }

    /// `inner` first, then `self`.
    pub(in crate::map_render) fn after(&self, inner: &Self) -> Self {
        Self(std::array::from_fn(|row| {
            let own = self.0[row];
            std::array::from_fn(|column| {
                let turned = (0..3)
                    .map(|axis| own[axis] * inner.0[axis][column])
                    .sum::<f32>();
                if column == 3 { turned + own[3] } else { turned }
            })
        }))
    }

    /// Of the linear part: negative mirrors the model, zero collapses it.
    pub(in crate::map_render) fn determinant(&self) -> f32 {
        let [a, b, c] = self.0;
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0])
    }
}

/// Object flags are a bit set, or the enum name when only one bit is set.
pub(in crate::map_render) fn is_overlay(flags: Option<&Kv3Value>) -> Result<bool> {
    Ok(match flags {
        None => false,
        Some(Kv3Value::String(names)) => names.split('|').any(|name| name.trim() == OVERLAY_NAME),
        Some(bits) => bits.unsigned()? & OVERLAY_FLAG != 0,
    })
}

/// The 32 bits of a word that is stored as a signed number when its top bit is
/// set, and as an unsigned one in other files.
pub(in crate::map_render) fn word(value: i64) -> Result<u32> {
    u32::try_from(value)
        .or_else(|_| i32::try_from(value).map(i32::cast_unsigned))
        .map_err(|_| invalid("value outside 32 bits"))
}

/// A tint stored as bytes. Some maps store a fourth one, which the reference
/// ignores.
pub(in crate::map_render) fn byte_tint(color: &Kv3Value) -> Result<[f32; 4]> {
    let channels = color.array()?;
    if channels.len() < 3 {
        return Err(invalid("placement tint with under three channels"));
    }
    let mut tint = [1.0; 4];
    for (slot, channel) in tint[..3].iter_mut().zip(channels) {
        #[allow(clippy::cast_possible_truncation, reason = "a byte value")]
        let channel = channel.float()? as f32;
        *slot = channel / 255.0;
    }
    Ok(tint)
}

#[cfg(test)]
mod tangent_tests {
    use super::Transform;

    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }

    #[test]
    fn mirrored_placement_flips_the_bitangent_sign() {
        let mirror = Transform([
            [-2.0, 0.0, 0.0, 5.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]);
        let mirrored = mirror.determinant() < 0.0;
        assert!(mirrored);
        // Before: N = +Z, T = +X, w = +1, so B = cross(N, T) * w = +Y.
        let placed = mirror.place_tangent([1.0, 0.0, 0.0, 1.0], mirrored);
        assert_eq!(placed, [-1.0, 0.0, 0.0, -1.0]);
        // The mirror leaves N and B alone; the rebuilt bitangent must still be +Y.
        let rebuilt =
            cross([0.0, 0.0, 1.0], [placed[0], placed[1], placed[2]]).map(|v| v * placed[3]);
        assert_eq!(rebuilt, [0.0, 1.0, 0.0]);
        let turn = Transform([
            [0.0, -1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]);
        assert_eq!(
            turn.place_tangent([1.0, 0.0, 0.0, -1.0], false),
            [0.0, 1.0, 0.0, -1.0]
        );
    }
}
