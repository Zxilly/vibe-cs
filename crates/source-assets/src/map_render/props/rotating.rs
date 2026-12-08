//! `func_rotating` spin, following the Source SDK `CFuncRotating` spawn flags.
//! Only rotators that start on move: entity inputs are not run.
use super::{Entity, spawnflags};

/// `SF_BRUSH_ROTATE_START_ON`.
const START_ON: u32 = 1;
/// `SF_BRUSH_ROTATE_BACKWARDS`.
const REVERSE: u32 = 2;
/// `SF_BRUSH_ROTATE_Z_AXIS`: Hammer's "Z axis" turns the roll angle.
const ROLL_AXIS: u32 = 4;
/// `SF_BRUSH_ROTATE_X_AXIS`: Hammer's "X axis" turns the pitch angle.
const PITCH_AXIS: u32 = 8;
/// The FGD default `maxspeed`, degrees per second.
const DEFAULT_MAX_SPEED: f64 = 100.0;

/// Degrees per second about Source pitch, yaw and roll, if the entity spins.
pub(super) fn spin(entity: &Entity) -> Option<[f32; 3]> {
    angular_velocity(
        spawnflags(entity).unwrap_or(0),
        entity.number("maxspeed").unwrap_or(DEFAULT_MAX_SPEED),
    )
}

fn angular_velocity(flags: u32, max_speed: f64) -> Option<[f32; 3]> {
    if flags & START_ON == 0 || !max_speed.is_finite() || max_speed == 0.0 {
        return None;
    }
    let sign = if flags & REVERSE == 0 { 1.0 } else { -1.0 };
    let axis = match (flags & ROLL_AXIS != 0, flags & PITCH_AXIS != 0) {
        (true, _) => 2,
        (false, true) => 0,
        (false, false) => 1,
    };
    let mut velocity = [0.0; 3];
    #[allow(clippy::cast_possible_truncation, reason = "degrees per second")]
    {
        velocity[axis] = (sign * max_speed) as f32;
    }
    Some(velocity)
}

#[cfg(test)]
mod tests {
    use super::angular_velocity;

    #[test]
    fn rotators_spin_only_when_started() {
        assert_eq!(angular_velocity(0, 100.0), None);
        assert_eq!(angular_velocity(1, 0.0), None);
        assert_eq!(angular_velocity(1, 90.0), Some([0.0, 90.0, 0.0]));
    }

    #[test]
    fn axis_and_direction_follow_spawnflags() {
        assert_eq!(angular_velocity(1 | 2, 45.0), Some([0.0, -45.0, 0.0]));
        assert_eq!(angular_velocity(1 | 4, 30.0), Some([0.0, 0.0, 30.0]));
        assert_eq!(angular_velocity(1 | 8, 30.0), Some([30.0, 0.0, 0.0]));
    }
}
