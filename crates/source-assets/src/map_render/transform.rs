//! Placements in Source space: the 3x4 transforms of world nodes, entities and
//! clutter, and the basis of a Source angle.
use super::invalid;
use crate::{Kv3Value, Result};

/// A row-major 3x4 placement applied to column vectors: `p' = R p + t`, with
/// the translation in the last element of each row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Transform(pub(super) [[f32; 4]; 3]);

impl Transform {
    pub(super) const IDENTITY: Self = Self([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// Scene objects store three rows, aggregate fragments twelve flat numbers.
    pub(super) fn read(value: &Kv3Value) -> Result<Self> {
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
    #[allow(clippy::many_single_char_names, reason = "quaternion terms")]
    pub(super) fn instance(position: [f32; 3], packed: u32, scale: f32) -> Result<Self> {
        let part = |shift: u32, most: u16| {
            #[allow(clippy::cast_possible_truncation, reason = "masked to eleven bits")]
            let bits = ((packed >> shift) & u32::from(most)) as u16;
            f32::from(bits) * (2.0 / f32::from(most)) - 1.0
        };
        let (x, y, z) = (part(0, 0x7ff), part(11, 0x3ff), part(21, 0x3ff));
        let length = (x * x + y * y + z * z).min(0.999_999);
        let sign = if packed >> 31 == 0 { 1.0 } else { -1.0 };
        let w = sign * (1.0 - length).sqrt();
        // The images of the three axes under the rotation.
        let columns = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y + z * w),
                2.0 * (x * z - y * w),
            ],
            [
                2.0 * (x * y - z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z + x * w),
            ],
            [
                2.0 * (x * z + y * w),
                2.0 * (y * z - x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ];
        Self::from_columns(columns, [scale; 3], position)
    }

    /// `p' = columns * (scales * p) + origin`: each column is the image of an
    /// axis, scaled by that axis's scale.
    pub(super) fn from_columns(
        columns: [[f32; 3]; 3],
        scales: [f32; 3],
        origin: [f32; 3],
    ) -> Result<Self> {
        Self(std::array::from_fn(|row| {
            [
                columns[0][row] * scales[0],
                columns[1][row] * scales[1],
                columns[2][row] * scales[2],
                origin[row],
            ]
        }))
        .finite()
    }

    fn finite(self) -> Result<Self> {
        if self.0.iter().flatten().any(|element| !element.is_finite()) {
            return Err(invalid("non-finite placement transform"));
        }
        Ok(self)
    }

    pub(super) fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        self.0
            .map(|row| row[0] * point[0] + row[1] * point[1] + row[2] * point[2] + row[3])
    }

    /// `inner` first, then `self`.
    pub(super) fn after(&self, inner: &Self) -> Self {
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
    pub(super) fn determinant(&self) -> f32 {
        let [a, b, c] = self.0;
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0])
    }
}

/// Rows forward, left and up of a Source angle `(pitch, yaw, roll)` in degrees.
pub(super) fn basis([pitch, yaw, roll]: [f32; 3]) -> [[f32; 3]; 3] {
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    [
        [cp * cy, cp * sy, -sp],
        [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, sr * cp],
        [cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp],
    ]
}
