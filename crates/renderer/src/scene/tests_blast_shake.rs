use glam::Vec3;

use super::{
    HE_SHAKE_DURATION_SEC, HE_SHAKE_RADIUS, RenderCombatEvent, he_blast_shake_angles,
    he_shake_envelope,
};

#[test]
fn he_shake_decays_over_time_and_falls_off_with_distance() {
    let near_fresh = he_shake_envelope(50.0, 0.02);
    let near_late = he_shake_envelope(50.0, 0.6);
    let far_fresh = he_shake_envelope(400.0, 0.02);
    assert!(near_fresh > 0.5);
    assert!(
        near_late < near_fresh * 0.2,
        "decays: {near_late} vs {near_fresh}"
    );
    assert!(
        far_fresh < near_fresh * 0.2,
        "distance falloff: {far_fresh}"
    );
    assert_eq!(he_shake_envelope(HE_SHAKE_RADIUS + 1.0, 0.02), 0.0);
    assert_eq!(he_shake_envelope(10.0, HE_SHAKE_DURATION_SEC + 0.01), 0.0);
    assert_eq!(
        he_shake_envelope(10.0, -0.1),
        0.0,
        "future blast (backward seek) is silent"
    );
}

#[test]
fn he_blast_shake_angles_only_shake_nearby_recent_he_detonations() {
    let he = RenderCombatEvent::GrenadeDetonate {
        tick: 1000.0,
        grenade: "hegrenade".to_owned(),
        position: [0.0, 0.0, 0.0],
        team: None,
        extinguished_tick: None,
    };
    let smoke = RenderCombatEvent::GrenadeDetonate {
        tick: 1000.0,
        grenade: "smokegrenade".to_owned(),
        position: [0.0, 0.0, 0.0],
        team: None,
        extinguished_tick: None,
    };
    let eye = Vec3::new(0.0, 64.0, 0.0);
    let shaking = he_blast_shake_angles(eye, std::slice::from_ref(&he), 1003.0, 64.0);
    assert!(shaking.length() > 1e-3, "close HE must shake: {shaking}");
    let far = he_blast_shake_angles(
        Vec3::new(2000.0, 64.0, 0.0),
        std::slice::from_ref(&he),
        1003.0,
        64.0,
    );
    assert_eq!(far, Vec3::ZERO);
    assert_eq!(
        he_blast_shake_angles(eye, &[smoke], 1003.0, 64.0),
        Vec3::ZERO
    );
    // Backward seek / round change: the detonation is in the future -> no shake.
    assert_eq!(
        he_blast_shake_angles(eye, std::slice::from_ref(&he), 900.0, 64.0),
        Vec3::ZERO
    );
    // Long after the blast: fully settled.
    assert_eq!(
        he_blast_shake_angles(eye, std::slice::from_ref(&he), 1000.0 + 64.0 * 2.0, 64.0),
        Vec3::ZERO
    );
}
