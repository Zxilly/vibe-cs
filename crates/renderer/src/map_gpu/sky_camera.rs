//! The 3D skybox view. VRF `SkyCamera.cs` places the sky in the world with
//! `world = R(angles) * (sky - origin) * scale + reference`, so the sky camera
//! is the inverse: `sky = R(angles)^-1 * (eye - reference) / scale + origin`.
use glam::{EulerRot, Quat, Vec3};
use vibe_cs_source_assets::SkyCamera;

use crate::camera::source_to_world;

/// Source pitch/yaw/roll in degrees as a Y-up rotation, matching the
/// convention of `prop_model_matrix`.
fn sky_rotation(source_angles_deg: [f32; 3]) -> Quat {
    let [pitch, yaw, roll] = source_angles_deg.map(f32::to_radians);
    Quat::from_euler(EulerRot::YZX, yaw, -pitch, roll)
}

/// Eye, forward and up of the sky pass for a world camera.
pub(crate) fn sky_camera_view(
    eye: Vec3,
    forward: Vec3,
    up: Vec3,
    reference: Vec3,
    camera: &SkyCamera,
) -> (Vec3, Vec3, Vec3) {
    let scale = camera.scale.max(1.0);
    let inverse = sky_rotation(camera.angles).inverse();
    let sky_eye = inverse * ((eye - reference) / scale) + source_to_world(camera.origin);
    (sky_eye, inverse * forward, inverse * up)
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use vibe_cs_source_assets::SkyCamera;

    use super::{sky_camera_view, sky_rotation};
    use crate::camera::source_to_world;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn zero_angles_reduce_to_the_scale_divide() {
        let camera = SkyCamera {
            origin: [100.0, 200.0, 300.0],
            scale: 16.0,
            angles: [0.0; 3],
        };
        let eye = Vec3::new(320.0, 64.0, -160.0);
        let reference = Vec3::new(32.0, 0.0, 16.0);
        let (sky_eye, forward, up) = sky_camera_view(eye, Vec3::X, Vec3::Y, reference, &camera);
        assert!(close(
            sky_eye,
            (eye - reference) / 16.0 + source_to_world(camera.origin)
        ));
        assert!(close(forward, Vec3::X));
        assert!(close(up, Vec3::Y));
    }

    #[test]
    fn sky_angles_rotate_the_view_back_into_sky_space() {
        let camera = SkyCamera {
            origin: [10.0, 20.0, 30.0],
            scale: 16.0,
            angles: [0.0, 90.0, 0.0],
        };
        let reference = Vec3::new(5.0, 6.0, 7.0);
        let sky_point = Vec3::new(14.0, 3.0, -9.0);
        let rotation = sky_rotation(camera.angles);
        // Where that sky point appears in the world.
        let world = rotation * ((sky_point - source_to_world(camera.origin)) * 16.0) + reference;
        let (sky_eye, forward, up) = sky_camera_view(world, Vec3::X, Vec3::Y, reference, &camera);
        assert!(close(sky_eye, sky_point));
        assert!(close(rotation * forward, Vec3::X));
        // Yaw only: up stays up, forward turns by 90 degrees about it.
        assert!(close(up, Vec3::Y));
        assert!(forward.dot(Vec3::X).abs() < 1e-3);
    }
}
