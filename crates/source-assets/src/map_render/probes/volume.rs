//! Light probe volume geometry, local coordinates, and distance queries.
use super::super::{entities::Entity, lighting::basis};

/// One light probe volume: a box of probes inside an atlas.
#[derive(Debug)]
pub(super) struct Volume {
    /// World to volume rotation, one axis a row.
    pub(super) rows: [[f32; 3]; 3],
    pub(super) origin: [f32; 3],
    pub(super) scales: [f32; 3],
    pub(super) mins: [f32; 3],
    pub(super) maxs: [f32; 3],
    /// Bounds in the world, to pass over most volumes quickly.
    pub(super) low: [f32; 3],
    pub(super) high: [f32; 3],
    /// Where the volume's probes start in the atlas, and how many there are.
    pub(super) offset: [usize; 3],
    pub(super) size: [usize; 3],
    /// Inner volumes have higher levels and win over outer ones.
    pub(super) level: f64,
    pub(super) irradiance: usize,
    pub(super) shadow: Option<usize>,
    /// How far in from each pair of faces, in world units along the volume's
    /// own axes, the volume fades out: `edge_fade_dists`, the key the same
    /// `env_combined_light_probe_volume` entities carry for their cubemap
    /// (see `reflections.rs`). Zero keeps that axis a hard edge.
    pub(super) edge_fade: [f32; 3],
}

impl Volume {
    pub(super) fn read(entity: &Entity) -> Option<Self> {
        let axes = |name: &str| -> Option<[usize; 3]> {
            let mut values = [0; 3];
            for (value, axis) in values.iter_mut().zip(['x', 'y', 'z']) {
                let number = entity.number(&format!("light_probe_{name}_{axis}"))?;
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked to be a small whole count"
                )]
                let count = (0.0..65_536.0)
                    .contains(&number)
                    .then_some(number as usize)?;
                *value = count;
            }
            Some(values)
        };
        let origin = entity.vector::<3>("origin")?;
        let scales = entity.vector::<3>("scales").unwrap_or([1.0; 3]);
        let mins = entity.vector::<3>("box_mins")?;
        let maxs = entity.vector::<3>("box_maxs")?;
        let size = axes("size")?;
        let rows = basis(entity.vector("angles").unwrap_or([0.0; 3]));
        if size.contains(&0) || (0..3).any(|i| maxs[i] <= mins[i] || scales[i] == 0.0) {
            return None;
        }
        // The world position of every corner: the rotation's inverse is its
        // transpose.
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for corner in 0..8 {
            let local: [f32; 3] = std::array::from_fn(|i| {
                let face = if corner >> i & 1 == 1 { &maxs } else { &mins };
                face[i] * scales[i]
            });
            for i in 0..3 {
                let world = origin[i]
                    + local[0] * rows[0][i]
                    + local[1] * rows[1][i]
                    + local[2] * rows[2][i];
                low[i] = low[i].min(world);
                high[i] = high[i].max(world);
            }
        }
        Some(Self {
            rows,
            origin,
            scales,
            mins,
            maxs,
            low,
            high,
            offset: axes("atlas")?,
            size,
            level: entity.number("indoor_outdoor_level").unwrap_or(0.0),
            irradiance: 0,
            shadow: None,
            edge_fade: entity
                .vector::<3>("edge_fade_dists")
                .unwrap_or([0.0; 3])
                .map(|edge| if edge.is_finite() { edge.max(0.0) } else { 0.0 }),
        })
    }

    /// Where `point` lies in the box, each axis from 0 to 1 when inside.
    pub(super) fn local(&self, point: [f32; 3]) -> [f32; 3] {
        let from: [f32; 3] = std::array::from_fn(|i| point[i] - self.origin[i]);
        std::array::from_fn(|i| {
            let rotated = dot(self.rows[i], from) / self.scales[i];
            (rotated - self.mins[i]) / (self.maxs[i] - self.mins[i])
        })
    }

    pub(super) fn contains(&self, point: [f32; 3]) -> bool {
        (0..3).all(|i| point[i] >= self.low[i] && point[i] <= self.high[i])
            && self
                .local(point)
                .iter()
                .all(|axis| (0.0..=1.0).contains(axis))
    }

    /// Squared distance from the box, measured along its own axes.
    pub(super) fn distance(&self, point: [f32; 3]) -> f32 {
        let local = self.local(point);
        (0..3)
            .map(|i| {
                let outside = (-local[i]).max(local[i] - 1.0).max(0.0);
                (outside * (self.maxs[i] - self.mins[i]) * self.scales[i]).powi(2)
            })
            .sum()
    }

    /// How much of the volume shows at `point`: 1 deeper than the fade
    /// distance from every face, falling linearly to 0 at a face, the product
    /// over the three axes.
    pub(super) fn fade(&self, point: [f32; 3]) -> f32 {
        let local = self.local(point);
        (0..3)
            .map(|i| {
                let fade = self.edge_fade[i];
                if fade <= 0.0 {
                    return 1.0;
                }
                let extent = (self.maxs[i] - self.mins[i]) * self.scales[i].abs();
                let inside = local[i].min(1.0 - local[i]).max(0.0) * extent;
                (inside / fade).min(1.0)
            })
            .product()
    }

    pub(super) fn volume(&self) -> f32 {
        (0..3)
            .map(|i| (self.maxs[i] - self.mins[i]) * self.scales[i].abs())
            .product()
    }
}

pub(super) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
