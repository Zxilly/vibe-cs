use glam::Vec3;

use super::{
    coverage::{ExtinguishLatch, fire_light_clusters, inferno_smoke_extinguished},
    types::{FireKind, GroundFireInput},
};

#[test]
fn inferno_dies_only_when_more_than_one_third_of_cells_are_smoked() {
    assert!(!inferno_smoke_extinguished(0, 0));
    assert!(!inferno_smoke_extinguished(0, 12));
    assert!(!inferno_smoke_extinguished(3, 9), "exactly 1/3 must keep burning");
    assert!(!inferno_smoke_extinguished(4, 12), "exactly 1/3 must keep burning");
    assert!(inferno_smoke_extinguished(4, 9));
    assert!(inferno_smoke_extinguished(5, 12));
    assert!(inferno_smoke_extinguished(1, 2));
}

#[test]
fn extinguish_latch_holds_until_fire_vanishes_or_clock_rewinds() {
    let fire = GroundFireInput::new(7, FireKind::Molotov, [0.0, 0.0, 0.0], 3.0);
    let mut latch = ExtinguishLatch::default();
    latch.begin_frame(std::slice::from_ref(&fire));
    latch.latch(fire.id, fire.age_sec);
    assert!(latch.is_extinguished(7));

    // Smoke thins later: the inferno stays dead.
    let later = GroundFireInput::new(7, FireKind::Molotov, [0.0, 0.0, 0.0], 4.5);
    latch.begin_frame(std::slice::from_ref(&later));
    assert!(latch.is_extinguished(7));

    // Backward seek before the extinguish moment re-ignites cleanly.
    let rewound = GroundFireInput::new(7, FireKind::Molotov, [0.0, 0.0, 0.0], 1.0);
    latch.begin_frame(std::slice::from_ref(&rewound));
    assert!(!latch.is_extinguished(7));

    // Round change (fire gone) drops the latch too.
    latch.latch(7, 1.0);
    latch.begin_frame(&[]);
    assert!(!latch.is_extinguished(7));
}

#[test]
fn wide_fires_split_into_two_flickering_light_clusters() {
    let narrow: Vec<(Vec3, f32)> = (0..8)
        .map(|i| (Vec3::new(i as f32 * 10.0, 0.0, 0.0), 1.0))
        .collect();
    assert_eq!(fire_light_clusters(&narrow).len(), 1);

    let wide: Vec<(Vec3, f32)> = (0..12)
        .map(|i| (Vec3::new(i as f32 * 30.0, 0.0, 5.0), 1.0))
        .collect();
    let clusters = fire_light_clusters(&wide);
    assert_eq!(clusters.len(), 2);
    assert!(clusters[0].centroid.x < clusters[1].centroid.x);
    assert_eq!(clusters[0].cells + clusters[1].cells, 12);
    assert_eq!(fire_light_clusters(&[]), Vec::new());
}
