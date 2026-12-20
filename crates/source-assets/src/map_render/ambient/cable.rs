//! Static Source 2 path cables. Bake the particle snapshot once per map, before
//! it is shared by the main view, skybox and subsequent camera changes.

use super::{
    Point,
    vpcf::{array, control_scalar, field_number, operation, vector},
};
use crate::Kv3Value;

#[derive(Debug)]
pub(super) struct CableSpring {
    dt: f32,
    gravity: Point,
    drag: f32,
    adjustment: f32,
    distances: [f32; 2],
    pre_simulation: Option<f32>,
    stop: f32,
}

impl CableSpring {
    pub(super) fn read(data: &Kv3Value) -> Option<Self> {
        let spring = operation(array(data, "m_Constraints"), "C_OP_RopeSpringConstraint")?;
        // Path ropes pass their authored slack in CP1.y. A literal or a
        // different control point would describe a different rest length.
        let rest = control_scalar(spring.get("m_flRestLength")?)?;
        if (rest.point, rest.component) != (1, 1) || rest.remap.is_some() {
            return None;
        }
        let movement = operation(array(data, "m_Operators"), "C_OP_BasicMovement")?;
        let stop = [
            field_number(data, "m_flStopSimulationAfterTime"),
            field_number(spring, "m_flOpEndFadeOutTime"),
            field_number(movement, "m_flOpEndFadeOutTime"),
        ]
        .into_iter()
        .flatten()
        .filter(|t| *t > 0.0)
        .fold(f32::INFINITY, f32::min);
        let min = field_number(spring, "m_flMinDistance")
            .unwrap_or(0.9)
            .max(0.0);
        let max = field_number(spring, "m_flMaxDistance")
            .unwrap_or(1.1)
            .max(min);
        Some(Self {
            dt: field_number(data, "m_flMaximumTimeStep").filter(|dt| *dt > 0.0 && *dt <= 0.1)?,
            gravity: vector(movement.get("m_Gravity")?)?,
            drag: field_number(movement, "m_fDrag")
                .unwrap_or_default()
                .clamp(0.0, 1.0),
            // C_OP_RopeSpringConstraint uses 15 for an omitted adjustment scale.
            adjustment: field_number(spring, "m_flAdjustmentScale").unwrap_or(15.0),
            distances: [min, max],
            pre_simulation: field_number(data, "m_flPreSimulationTime").filter(|t| *t > 0.0),
            stop,
        })
    }

    pub(super) fn settle(&self, particles: &mut [Point], rest: f32, simulation_time: f32) {
        if rest <= 0.0 {
            return;
        }
        let duration = self
            .pre_simulation
            .unwrap_or(simulation_time)
            .min(self.stop);
        // Authored VPCFs have a fixed timestep. Bound work for malformed assets.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = (duration / self.dt).round().clamp(0.0, 4096.0) as u32;
        let acceleration = self.gravity.map(|a| a * self.dt * self.dt);
        let keep = (1.0 - self.drag).powf(30.0 * self.dt);
        let strength = self.adjustment * self.dt;
        let [min, max] = self.distances.map(|d| d * rest);
        let last = particles.len() - 1;
        let mut previous = particles.to_vec();
        for _ in 0..steps {
            for (p, prev) in particles[1..last].iter_mut().zip(&mut previous[1..last]) {
                let current = *p;
                for axis in 0..3 {
                    p[axis] += (current[axis] - prev[axis]) * keep + acceleration[axis];
                }
                *prev = current;
            }
            // The solver walks from the first pin to the last. Each correction
            // changes the next spring's input in the same pass. A free pair
            // shares the correction, while a pinned neighbour takes none.
            for i in 0..last {
                let delta: Point = std::array::from_fn(|j| particles[i + 1][j] - particles[i][j]);
                let [x, y, z] = delta;
                let length = (x * x + (y * y + z * z)).sqrt();
                let error = length - length.clamp(min, max);
                let weight = if i == 0 || i + 1 == last { 1.0 } else { 0.5 };
                let correction = error * strength * weight / length.max(f32::EPSILON);
                for (axis, difference) in delta.into_iter().enumerate() {
                    let shift = difference * correction;
                    if i != 0 {
                        particles[i][axis] += shift;
                    }
                    if i + 1 != last {
                        particles[i + 1][axis] -= shift;
                    }
                }
            }
        }
    }
}
