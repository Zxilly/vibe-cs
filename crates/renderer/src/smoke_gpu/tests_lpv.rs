//! Wave 10C-2c: official `smoke_volume_lpv` probe-volume pick (lpv.vfx:176-282).
use vibe_cs_source_assets::NativeProbeVolume;

use super::lpv_pick::{lpv_cell_half_diagonal, pick_probe_volume, probe_volume_candidates};

fn boxed(origin: [f32; 3], half: f32, priority: i32) -> NativeProbeVolume {
    NativeProbeVolume {
        origin,
        rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        scales: [1.0; 3],
        mins: [-half; 3],
        maxs: [half; 3],
        dimensions: [1, 1, 1],
        irradiance_rgb9e5: vec![0; 6],
        sun_dimensions: [1, 1, 1],
        sun: vec![255],
        edge_fade_dists: [0.0; 3],
        priority,
    }
}

fn all(v: &[NativeProbeVolume]) -> Vec<usize> {
    (0..v.len()).collect()
}

#[test]
fn inside_higher_priority_wins_regardless_of_metric() {
    // Volume 1 is centred on p (metric 0) but priority 0; volume 2 is off-centre with priority 1.
    let v = vec![
        boxed([5000.0; 3], 10.0, 9),
        boxed([0.0; 3], 100.0, 0),
        boxed([50.0, 0.0, 0.0], 100.0, 1),
    ];
    assert_eq!(pick_probe_volume(&v, [0.0; 3], &all(&v)), 2);
}

#[test]
fn equal_priority_inside_picks_smaller_local_length_and_later_on_ties() {
    let v = vec![
        boxed([30.0, 0.0, 0.0], 100.0, 0),
        boxed([10.0, 0.0, 0.0], 100.0, 0),
        boxed([-30.0, 0.0, 0.0], 100.0, 0),
    ];
    assert_eq!(pick_probe_volume(&v, [0.0; 3], &all(&v)), 1);
    let tie = vec![
        boxed([30.0, 0.0, 0.0], 100.0, 0),
        boxed([-30.0, 0.0, 0.0], 100.0, 0),
    ];
    assert_eq!(
        pick_probe_volume(&tie, [0.0; 3], &all(&tie)),
        1,
        "only `>` skips: an equal metric goes to the later volume"
    );
}

#[test]
fn inside_beats_outside_and_outside_ignores_priority() {
    let v = vec![
        boxed([0.0, 0.0, 50.0], 100.0, 0),
        boxed([0.0, 0.0, -110.0], 100.0, 5),
    ];
    // p = 0 lies inside volume 0 (z -50..150) and 10u outside volume 1 (z -210..-10).
    assert_eq!(pick_probe_volume(&v, [0.0; 3], &all(&v)), 0);
    let outside = vec![
        boxed([0.0, 0.0, 112.0], 100.0, 0),
        boxed([0.0, 0.0, -105.0], 100.0, -7),
    ];
    // Box distances 12 and 5: the smaller wins, priority is not consulted for outside volumes.
    assert_eq!(pick_probe_volume(&outside, [0.0; 3], &all(&outside)), 1);
}

#[test]
fn outside_volumes_beyond_cell_half_diagonal_fall_back_to_volume_zero() {
    let h = lpv_cell_half_diagonal();
    assert!((h - 300.0f32.sqrt()).abs() < 1e-6);
    // Volume 1 is 17.0u away (accepted), volume 2 is 17.5u away (rejected).
    let near = vec![
        boxed([9000.0; 3], 10.0, 0),
        boxed([0.0, 0.0, 117.0], 100.0, 0),
    ];
    assert_eq!(pick_probe_volume(&near, [0.0; 3], &all(&near)), 1);
    let far = vec![
        boxed([9000.0; 3], 10.0, 0),
        boxed([0.0, 0.0, 117.5], 100.0, 0),
    ];
    assert_eq!(
        pick_probe_volume(&far, [0.0; 3], &all(&far)),
        0,
        "uint(max(0, -1)) = volume 0"
    );
}

#[test]
fn candidate_cull_never_changes_the_pick() {
    let v = vec![
        boxed([9000.0; 3], 10.0, 0),
        boxed([0.0; 3], 100.0, 0),
        boxed([400.0, 0.0, 0.0], 100.0, 1),
        boxed([0.0, 0.0, -2000.0], 50.0, 3),
    ];
    let centre = [37.0, -12.0, 5.0];
    let candidates = probe_volume_candidates(&v, centre, 310.0);
    assert!(!candidates.contains(&3) && !candidates.contains(&0));
    for i in 0..32 {
        for j in 0..32 {
            let p = [
                centre[0] + (i as f32 - 15.5) * 20.0,
                centre[1] + (j as f32 - 15.5) * 20.0,
                centre[2],
            ];
            assert_eq!(
                pick_probe_volume(&v, p, &candidates),
                pick_probe_volume(&v, p, &all(&v))
            );
        }
    }
}
