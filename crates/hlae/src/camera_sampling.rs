//! The sampling authority for HLAE preview and geometric diagnostics.
//! Spherical cubic follows advancedfx v2.191.1's qspline CC0 algorithm;
//! see `licenses/` and the fixture provenance in `tests/fixtures/`.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    CameraPosition, CameraRotation, CameraShot, HlaeError, PositionInterpolation,
    RotationInterpolation,
};

mod quaternion;
use quaternion::{QuaternionSpline, from_angles, slerp};

#[cfg(test)]
mod native_game_validation;

pub const CAMERA_PREVIEW_FPS: u32 = 30;
const MAXIMUM_SAMPLES: u32 = 100_000;

/// One Rust-sampled camera pose. Quaternion order is x, y, z, w, in Source axes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct CameraSample {
    pub time_seconds: f64,
    pub tick: f64,
    pub position: CameraPosition,
    pub quaternion: [f64; 4],
    pub fov: f64,
}

/// A validated shot sampled at a fixed presentation rate, including its endpoint.
/// Both diagnostic and display callers consume these poses, without resampling
/// the campath in JavaScript.
///
/// # Errors
/// Rejects invalid shots, tick rates, frame rates and oversized sample requests.
pub fn sample_camera_shot(
    shot: &CameraShot,
    tick_rate: f64,
    fps: u32,
) -> Result<Vec<CameraSample>, HlaeError> {
    if !tick_rate.is_finite() || !(1.0..=256.0).contains(&tick_rate) || !(1..=240).contains(&fps) {
        return Err(HlaeError::InvalidPlan(
            "camera sampling requires a valid tick rate and 1-240 fps".to_owned(),
        ));
    }
    crate::validate::validate_shot(shot, tick_rate, &mut Vec::new())?;
    let duration =
        f64::from(u32::try_from(shot.end_tick - shot.start_tick).unwrap_or(u32::MAX)) / tick_rate;
    let intervals = (duration * f64::from(fps)).ceil();
    if intervals >= f64::from(MAXIMUM_SAMPLES) {
        return Err(HlaeError::InvalidPlan(
            "camera preview exceeds its 100000 sample limit".to_owned(),
        ));
    }
    let path = SamplePath::new(shot, tick_rate);
    // The requested count is bounded above before this conversion.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let intervals = intervals as u32;
    let mut result = Vec::with_capacity(intervals as usize + 1);
    for index in 0..=intervals {
        let time = (f64::from(index) / f64::from(fps)).min(duration);
        result.push(path.at(
            time,
            f64::from(u32::try_from(shot.start_tick).unwrap_or(u32::MAX)) + time * tick_rate,
        ));
    }
    // Preserve exact corners between presentation frames. A native viewer
    // interpolates adjacent poses and would otherwise round off the corner.
    if shot.position_interpolation == PositionInterpolation::LinearWithFov {
        for (key, time) in shot.keyframes.iter().zip(&path.times) {
            result.push(path.at(
                *time,
                f64::from(u32::try_from(key.tick).unwrap_or(u32::MAX)),
            ));
        }
        result.sort_by(|a, b| a.tick.total_cmp(&b.tick));
        result.dedup_by(|a, b| a.tick.total_cmp(&b.tick).is_eq());
    }
    Ok(result)
}

/// Evaluate a cut through a linear campath, holding beyond either end.
/// Uses Source Z-Y-X rotations and the same shortest arc as the XML sampler.
#[must_use]
pub fn linear_key_at(keys: &[crate::CameraKeyframe], tick: u64) -> Option<crate::CameraKeyframe> {
    let right = keys.partition_point(|k| k.tick < tick);
    let mut key = keys.get(right).or_else(|| keys.last())?.clone();
    if right > 0 && right < keys.len() && key.tick != tick {
        let previous = &keys[right - 1];
        let fraction = f64::from(u32::try_from(tick - previous.tick).ok()?)
            / f64::from(u32::try_from(key.tick - previous.tick).ok()?);
        let blend = |x: f64, y: f64| x + (y - x) * fraction;
        key.position = CameraPosition {
            x: blend(previous.position.x, key.position.x),
            y: blend(previous.position.y, key.position.y),
            z: blend(previous.position.z, key.position.z),
        };
        key.fov = blend(previous.fov, key.fov);
        let start = from_angles(previous.rotation);
        let mut end = from_angles(key.rotation);
        if quaternion::dot4(start, end) < 0.0 {
            end = end.map(|v| -v);
        }
        key.rotation = quaternion_to_angles(slerp(start, end, fraction));
    }
    key.tick = tick;
    Some(key)
}

/// Evaluate a cut through a clamped C2 cubic campath, holding beyond either end.
/// Matches HLAE's zero-endpoint-velocity cubic position/FOV spline and spherical
/// cubic quaternion spline (`qspline`) for 3+ keys, and smoothstep (`3t^2 - 2t^3`)
/// zero-endpoint-velocity interpolation for 2 keys.
#[must_use]
pub fn cubic_key_at(
    keys: &[crate::CameraKeyframe],
    tick: u64,
    tick_rate: f64,
) -> Option<crate::CameraKeyframe> {
    if !tick_rate.is_finite() || !(1.0..=256.0).contains(&tick_rate) {
        return None;
    }
    let first = keys.first()?;
    let last = keys.last()?;
    if tick <= first.tick {
        let mut held = first.clone();
        held.tick = tick;
        return Some(held);
    }
    if tick >= last.tick {
        let mut held = last.clone();
        held.tick = tick;
        return Some(held);
    }
    let right = keys.partition_point(|k| k.tick < tick);
    if let Some(exact) = keys.get(right)
        && exact.tick == tick
    {
        return Some(exact.clone());
    }
    if keys.len() < 3 {
        let previous = &keys[right - 1];
        let next = &keys[right];
        let fraction = f64::from(u32::try_from(tick - previous.tick).ok()?)
            / f64::from(u32::try_from(next.tick - previous.tick).ok()?);
        let smooth = fraction * fraction * (3.0 - 2.0 * fraction);
        let blend = |a: f64, b: f64| a + (b - a) * smooth;
        let start = from_angles(previous.rotation);
        let mut end = from_angles(next.rotation);
        if quaternion::dot4(start, end) < 0.0 {
            end = end.map(|v| -v);
        }
        return Some(crate::CameraKeyframe {
            tick,
            position: CameraPosition {
                x: blend(previous.position.x, next.position.x),
                y: blend(previous.position.y, next.position.y),
                z: blend(previous.position.z, next.position.z),
            },
            rotation: quaternion_to_angles(slerp(start, end, smooth)),
            fov: blend(previous.fov, next.fov),
        });
    }

    let base_tick = first.tick;
    let times = keys
        .iter()
        .map(|key| {
            let delta = u32::try_from(key.tick.checked_sub(base_tick)?).ok()?;
            Some(serialized_camera_value(f64::from(delta) / tick_rate))
        })
        .collect::<Option<Vec<_>>>()?;
    if times.windows(2).any(|pair| pair[1] <= pair[0]) {
        return None;
    }
    let values = keys
        .iter()
        .map(|key| {
            [key.position.x, key.position.y, key.position.z, key.fov].map(serialized_camera_value)
        })
        .collect::<Vec<_>>();
    let mut rotations = Vec::with_capacity(keys.len());
    for key in keys {
        let mut quaternion = from_angles(CameraRotation {
            pitch: serialized_camera_value(key.rotation.pitch),
            yaw: serialized_camera_value(key.rotation.yaw),
            roll: serialized_camera_value(key.rotation.roll),
        });
        if rotations
            .last()
            .is_some_and(|previous| quaternion::dot4(*previous, quaternion) < 0.0)
        {
            quaternion = quaternion.map(|value| -value);
        }
        rotations.push(quaternion);
    }
    let slopes = clamped_slopes(&times, &values);
    let spline = QuaternionSpline::new(&times, &rotations);
    let target_time = serialized_camera_value(
        f64::from(u32::try_from(tick.checked_sub(base_tick)?).ok()?) / tick_rate,
    )
    .clamp(times[0], *times.last()?);
    let left = times
        .partition_point(|value| *value <= target_time)
        .saturating_sub(1)
        .min(times.len() - 2);
    let interval = times[left + 1] - times[left];
    let amount = (target_time - times[left]) / interval;
    let sampled_values: [f64; 4] = std::array::from_fn(|axis| {
        hermite(
            values[left][axis],
            values[left + 1][axis],
            slopes[left][axis] * interval,
            slopes[left + 1][axis] * interval,
            amount,
        )
    });
    let quaternion = spline.at(left, amount, rotations[left]);
    Some(crate::CameraKeyframe {
        tick,
        position: CameraPosition {
            x: sampled_values[0],
            y: sampled_values[1],
            z: sampled_values[2],
        },
        rotation: quaternion_to_angles(quaternion),
        fov: sampled_values[3].clamp(1.0, 179.0),
    })
}

fn quaternion_to_angles([x, y, z, w]: [f64; 4]) -> CameraRotation {
    let sin_pitch = (2.0 * (w * y - z * x)).clamp(-1.0, 1.0);
    let (yaw, roll) = if sin_pitch.abs() >= 1.0 - 1e-12 {
        (2.0 * z.atan2(w), 0.0)
    } else {
        (
            (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z)),
            (2.0 * (w * x + y * z)).atan2(1.0 - 2.0 * (x * x + y * y)),
        )
    };
    CameraRotation {
        pitch: sin_pitch.asin().to_degrees(),
        yaw: yaw.to_degrees(),
        roll: roll.to_degrees(),
    }
}

/// The XML writer uses six decimal places. Share that quantization with the
/// sampler so non-power-of-two tick rates use the same knots as HLAE's loader.
pub(crate) fn serialized_camera_value(value: f64) -> f64 {
    value.trunc() + (value.fract() * 1_000_000.0).round() / 1_000_000.0
}

struct SamplePath {
    times: Vec<f64>,
    values: Vec<[f64; 4]>,
    slopes: Vec<[f64; 4]>,
    rotations: Vec<[f64; 4]>,
    spline: Option<QuaternionSpline>,
    position_mode: PositionInterpolation,
}

impl SamplePath {
    fn new(shot: &CameraShot, tick_rate: f64) -> Self {
        let times = shot
            .keyframes
            .iter()
            .map(|key| {
                serialized_camera_value(
                    f64::from(u32::try_from(key.tick - shot.start_tick).unwrap_or(u32::MAX))
                        / tick_rate,
                )
            })
            .collect::<Vec<_>>();
        let values = shot
            .keyframes
            .iter()
            .map(|key| {
                [key.position.x, key.position.y, key.position.z, key.fov]
                    .map(serialized_camera_value)
            })
            .collect::<Vec<_>>();
        let mut rotations = Vec::with_capacity(shot.keyframes.len());
        for key in &shot.keyframes {
            let mut quaternion = from_angles(CameraRotation {
                pitch: serialized_camera_value(key.rotation.pitch),
                yaw: serialized_camera_value(key.rotation.yaw),
                roll: serialized_camera_value(key.rotation.roll),
            });
            if rotations
                .last()
                .is_some_and(|previous| quaternion::dot4(*previous, quaternion) < 0.0)
            {
                quaternion = quaternion.map(|value| -value);
            }
            rotations.push(quaternion);
        }
        let slopes = clamped_slopes(&times, &values);
        let spline = (shot.rotation_interpolation == RotationInterpolation::SphericalCubic)
            .then(|| QuaternionSpline::new(&times, &rotations));
        Self {
            times,
            values,
            slopes,
            rotations,
            spline,
            position_mode: shot.position_interpolation,
        }
    }

    fn at(&self, time: f64, tick: f64) -> CameraSample {
        let end = self.times.len() - 1;
        let time = time.clamp(self.times[0], self.times[end]);
        let left = self
            .times
            .partition_point(|value| *value <= time)
            .saturating_sub(1)
            .min(end - 1);
        let interval = self.times[left + 1] - self.times[left];
        let amount = (time - self.times[left]) / interval;
        let mut values = [0.0; 4];
        for (axis, value) in values.iter_mut().enumerate() {
            *value = if self.position_mode == PositionInterpolation::LinearWithFov
                || (axis < 3 && self.position_mode == PositionInterpolation::Linear)
            {
                self.values[left][axis] * (1.0 - amount) + self.values[left + 1][axis] * amount
            } else {
                hermite(
                    self.values[left][axis],
                    self.values[left + 1][axis],
                    self.slopes[left][axis] * interval,
                    self.slopes[left + 1][axis] * interval,
                    amount,
                )
            };
        }
        let quaternion = match &self.spline {
            None => slerp(self.rotations[left], self.rotations[left + 1], amount),
            Some(spline) => spline.at(left, amount, self.rotations[left]),
        };
        CameraSample {
            time_seconds: time,
            tick,
            position: CameraPosition {
                x: values[0],
                y: values[1],
                z: values[2],
            },
            quaternion,
            fov: values[3],
        }
    }
}

// Solve for first derivatives of the clamped C2 cubic spline. HLAE uses zero
// endpoint velocity for both position and FOV; it is not a natural spline or a
// Catmull-Rom curve. The tridiagonal system is evaluated once per shot.
fn clamped_slopes(times: &[f64], values: &[[f64; 4]]) -> Vec<[f64; 4]> {
    let count = times.len();
    let mut diagonal = vec![1.0; count];
    let mut upper = vec![0.0; count];
    let mut rhs = vec![[0.0; 4]; count];
    for index in 1..count - 1 {
        let before = times[index] - times[index - 1];
        let after = times[index + 1] - times[index];
        let factor = after / diagonal[index - 1];
        diagonal[index] = 2.0 * (before + after) - factor * upper[index - 1];
        upper[index] = before;
        for axis in 0..4 {
            rhs[index][axis] = 3.0
                * (after * (values[index][axis] - values[index - 1][axis]) / before
                    + before * (values[index + 1][axis] - values[index][axis]) / after)
                - factor * rhs[index - 1][axis];
        }
    }
    for index in (1..count - 1).rev() {
        rhs[index] = std::array::from_fn(|axis| {
            (rhs[index][axis] - upper[index] * rhs[index + 1][axis]) / diagonal[index]
        });
    }
    rhs
}

fn hermite(start: f64, end: f64, start_slope: f64, end_slope: f64, amount: f64) -> f64 {
    let square = amount * amount;
    let cube = square * amount;
    (2.0 * cube - 3.0 * square + 1.0) * start
        + (cube - 2.0 * square + amount) * start_slope
        + (-2.0 * cube + 3.0 * square) * end
        + (cube - square) * end_slope
}

#[cfg(test)]
mod cubic_key_tests {
    use super::*;
    use crate::CameraKeyframe;

    fn key(tick: u64, x: f64, y: f64, yaw: f64, fov: f64) -> CameraKeyframe {
        CameraKeyframe {
            tick,
            position: CameraPosition { x, y, z: 0.0 },
            rotation: CameraRotation {
                pitch: 0.0,
                yaw,
                roll: 0.0,
            },
            fov,
        }
    }

    #[test]
    fn cubic_key_at_matches_clamped_cubic_spline_sampler() {
        let keys = vec![
            key(100, 0.0, 0.0, 0.0, 90.0),
            key(132, 40.0, 30.0, 35.0, 82.0),
            key(164, 80.0, 10.0, 70.0, 76.0),
            key(196, 120.0, 40.0, 90.0, 70.0),
        ];
        let shot = CameraShot {
            id: "cubic_probe".to_owned(),
            start_tick: 100,
            end_tick: 196,
            position_interpolation: PositionInterpolation::Cubic,
            rotation_interpolation: RotationInterpolation::SphericalCubic,
            keyframes: keys.clone(),
        };
        let samples = sample_camera_shot(&shot, 64.0, 64).expect("sample cubic shot");
        // Check interior tick 148 (sample index 48).
        let expected = &samples[48];
        let evaluated = cubic_key_at(&keys, 148, 64.0).expect("cubic key at 148");
        assert!((evaluated.position.x - expected.position.x).abs() < 1e-4);
        assert!((evaluated.position.y - expected.position.y).abs() < 1e-4);
        assert!((evaluated.fov - expected.fov).abs() < 1e-4);
        let q_eval = from_angles(evaluated.rotation);
        assert!(quaternion::dot4(q_eval, expected.quaternion).abs() > 1.0 - 1e-5);

        // Endpoints hold beyond either end.
        assert_eq!(cubic_key_at(&keys, 50, 64.0).unwrap().position.x, 0.0);
        assert_eq!(cubic_key_at(&keys, 250, 64.0).unwrap().position.x, 120.0);
    }

    #[test]
    fn cubic_key_at_supports_two_key_smoothstep_and_three_key_spline() {
        let two = vec![
            key(100, 0.0, 0.0, 0.0, 90.0),
            key(164, 100.0, 0.0, 90.0, 70.0),
        ];
        let quarter = cubic_key_at(&two, 116, 64.0).unwrap();
        assert!((quarter.position.x - 15.625).abs() < 1e-6);
        assert!((quarter.fov - (90.0 - 20.0 * 0.15625)).abs() < 1e-6);

        let three = vec![
            key(100, 0.0, 0.0, 0.0, 90.0),
            key(132, 50.0, 40.0, 45.0, 80.0),
            key(164, 100.0, 0.0, 90.0, 70.0),
        ];
        let mid = cubic_key_at(&three, 116, 64.0).unwrap();
        assert!(mid.position.x.is_finite() && mid.position.y.is_finite());
        assert!(mid.position.y > 0.0 && mid.position.y < 40.0);
    }
}
