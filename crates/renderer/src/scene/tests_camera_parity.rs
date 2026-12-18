//! Follow-camera target and POV eye parity with CS2 view offsets.

use glam::Vec3;

use super::{RenderPlayerState, follow_camera_target};

#[test]
fn follow_camera_orbits_player_eye_height_standing_and_crouched() {
    let mut player = RenderPlayerState {
        position: [100.0, 200.0, 8.0],
        ..RenderPlayerState::default()
    };
    let standing = follow_camera_target(&player);
    assert!(
        standing.distance(Vec3::new(100.0, 8.0 + 64.093_81, -200.0)) < 1e-3,
        "{standing:?}"
    );
    player.duck = 1.0;
    let crouched = follow_camera_target(&player);
    assert!(
        (crouched.y - (8.0 + 46.044_968)).abs() < 1e-3,
        "{crouched:?}"
    );
    player.eye_offset_z = Some(55.0);
    assert!((follow_camera_target(&player).y - 63.0).abs() < 1e-4);
}
