use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use super::SOURCE_TO_WORLD_MAT;
use super::ik::{LimbChain, apply_two_bone_ik, plant_feet, solve_two_bone};

const EPS: f32 = 1e-3;

/// Pelvis + two legs (`leg_upper -> leg_lower -> ankle -> ball`) in Source Z-up model space.
fn leg_skeleton() -> (Vec<Option<usize>>, HashMap<String, usize>, Vec<Mat4>) {
    let mut parents = vec![None];
    let mut names = vec!["pelvis".to_owned()];
    let mut world = vec![Mat4::from_translation(Vec3::new(0.0, 0.0, 38.0))];
    for (side, y) in [("l", 4.0_f32), ("r", -4.0)] {
        let base = names.len();
        for (i, (name, pos)) in [
            ("leg_upper", Vec3::new(0.0, y, 36.0)),
            ("leg_lower", Vec3::new(1.5, y, 19.0)),
            ("ankle", Vec3::new(0.0, y, 3.0)),
            ("ball", Vec3::new(4.0, y, 1.0)),
        ]
        .into_iter()
        .enumerate()
        {
            names.push(format!("{name}_{side}"));
            parents.push(Some(if i == 0 { 0 } else { base + i - 1 }));
            world.push(Mat4::from_translation(pos));
        }
    }
    let index = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i))
        .collect();
    (parents, index, world)
}

fn legs(parents: &[Option<usize>], index: &HashMap<String, usize>) -> [Option<LimbChain>; 2] {
    ["l", "r"].map(|s| {
        LimbChain::resolve(
            index,
            parents,
            [
                &format!("leg_upper_{s}"),
                &format!("leg_lower_{s}"),
                &format!("ankle_{s}"),
            ],
            Vec3::X,
        )
    })
}

fn pos(m: Mat4) -> Vec3 {
    m.w_axis.truncate()
}

#[test]
fn two_bone_reaches_target_and_preserves_lengths() {
    let (a, b, c) = (
        Vec3::new(0.0, 0.0, 40.0),
        Vec3::new(2.0, 0.0, 20.0),
        Vec3::ZERO,
    );
    let target = Vec3::new(3.0, 1.0, 8.0);
    let (nb, nc) = solve_two_bone(a, b, c, target, b);
    assert!(
        (nc - target).length() < EPS,
        "end must reach target: {nc:?}"
    );
    assert!(((nb - a).length() - (b - a).length()).abs() < EPS);
    assert!(((nc - nb).length() - (c - b).length()).abs() < EPS);
    assert!(nb.x > 0.0, "knee must keep bending toward the forward pole");
}

#[test]
fn two_bone_pole_selects_bend_side() {
    let (a, b, c) = (
        Vec3::new(0.0, 0.0, 40.0),
        Vec3::new(0.0, 0.0, 20.0),
        Vec3::ZERO,
    );
    let target = Vec3::new(0.0, 0.0, 12.0);
    let (forward, _) = solve_two_bone(a, b, c, target, a + Vec3::new(10.0, 0.0, -20.0));
    let (back, _) = solve_two_bone(a, b, c, target, a + Vec3::new(-10.0, 0.0, -20.0));
    assert!(forward.x > 1.0 && back.x < -1.0, "{forward:?} / {back:?}");
}

#[test]
fn two_bone_clamps_unreachable_target_to_full_extension() {
    let (a, b, c) = (
        Vec3::new(0.0, 0.0, 40.0),
        Vec3::new(2.0, 0.0, 20.0),
        Vec3::ZERO,
    );
    let l = (b - a).length() + (c - b).length();
    let target = Vec3::new(0.0, 0.0, -200.0);
    let (nb, nc) = solve_two_bone(a, b, c, target, b);
    let reach = (nc - a).length();
    assert!(
        reach <= l + EPS && reach > l * 0.999,
        "reach {reach} vs {l}"
    );
    assert!((nc - a).normalize().dot(Vec3::NEG_Z) > 0.9999);
    assert!(nb.is_finite() && ((nb - a).length() - (b - a).length()).abs() < EPS);
}

#[test]
fn chain_ik_moves_descendants_rigidly_and_keeps_end_rotation() {
    let (parents, index, mut world) = leg_skeleton();
    let chain = legs(&parents, &index)[0].clone().expect("left leg chain");
    let ball = index["ball_l"];
    let toe_offset = pos(world[ball]) - pos(world[chain.end]);
    let target = pos(world[chain.end]) + Vec3::new(0.0, 0.0, 7.0);
    assert!(apply_two_bone_ik(
        &mut world,
        &chain,
        target,
        Some(Quat::IDENTITY)
    ));
    assert!((pos(world[chain.end]) - target).length() < EPS);
    assert!((pos(world[ball]) - pos(world[chain.end]) - toe_offset).length() < EPS);
    let (_, rot, _) = world[chain.end].to_scale_rotation_translation();
    assert!(rot.angle_between(Quat::IDENTITY) < 1e-3);
    assert!(
        pos(world[chain.lower]).x > 1.5,
        "knee bends further forward"
    );
}

#[test]
fn lowering_and_retracting_the_grip_carries_the_elbow_plane_with_it() {
    let names = ["upper", "lower", "palm"];
    let index = names
        .iter()
        .enumerate()
        .map(|(i, name)| ((*name).to_owned(), i))
        .collect();
    let chain = LimbChain::resolve(&index, &[None, Some(0), Some(1)], names, Vec3::NEG_Z).unwrap();
    let shoulder = Vec3::new(7.4, 8.1, 54.7);
    let elbow = Vec3::new(18.2, 7.4, 50.0);
    let palm = Vec3::new(22.7, -1.8, 54.4);
    let mut world = [shoulder, elbow, palm].map(Mat4::from_translation);
    let target = palm + Vec3::new(-4.0, 0.0, -5.3);
    assert!(apply_two_bone_ik(
        &mut world,
        &chain,
        target,
        Some(Quat::IDENTITY)
    ));
    let bent = pos(world[1]);
    assert!((pos(world[2]) - target).length() < EPS);
    assert!(bent.z < elbow.z - 2.0);
    assert!((bent.distance(shoulder) - elbow.distance(shoulder)).abs() < EPS);
    assert!((bent.distance(target) - elbow.distance(palm)).abs() < EPS);
}

#[test]
fn foot_ik_drops_pelvis_to_lower_foot_and_lifts_higher_foot_on_stairs() {
    let (parents, index, mut world) = leg_skeleton();
    let legs = legs(&parents, &index);
    let mut player_world = SOURCE_TO_WORLD_MAT;
    // Source +Y (left) maps to renderer -Z: left foot on the lower stair, right foot one step up.
    let ground = |column: Vec3| Some(if column.z < 0.0 { -6.0 } else { 2.0 });
    plant_feet(&legs, &mut world, &mut player_world, 0.0, 0.0, ground);

    assert!(
        (player_world.w_axis.y + 6.0).abs() < EPS,
        "pelvis drops to the lower foot"
    );
    let ankle_y = |i: usize| player_world.transform_point3(pos(world[i])).y;
    let (l, r) = (legs[0].as_ref().unwrap().end, legs[1].as_ref().unwrap().end);
    assert!(
        (ankle_y(l) - (-6.0 + 3.0)).abs() < EPS,
        "left boot flush: {}",
        ankle_y(l)
    );
    assert!(
        (ankle_y(r) - (2.0 + 3.0)).abs() < EPS,
        "right boot flush: {}",
        ankle_y(r)
    );
}

#[test]
fn flat_render_mesh_offset_keeps_the_recorded_hull_height() {
    let (parents, index, mut world) = leg_skeleton();
    let legs = legs(&parents, &index);
    let before = world.clone();
    let mut player_world = SOURCE_TO_WORLD_MAT;
    for height in [88.0, 90.5] {
        let pelvis = plant_feet(&legs, &mut world, &mut player_world, 89.0625, 0., |_| {
            Some(height)
        });
        assert_eq!(pelvis, 0.0);
        assert_eq!(player_world, SOURCE_TO_WORLD_MAT);
        assert_eq!(world, before);
    }
}

#[test]
fn rising_hull_follows_recorded_view_lag_once_between_the_boot_and_hull() {
    let (parents, index, original) = leg_skeleton();
    let legs = legs(&parents, &index);
    // The hull has reached the step while both feet are still below it.
    let ground = |column: Vec3| Some(if column.z < 0.0 { -10.0 } else { -8.5 });
    for (view_step, expected) in [(0., -1.5), (-6.8, -6.8), (-14., -10.), (3., -1.5)] {
        let mut player_world = SOURCE_TO_WORLD_MAT;
        let mut world = original.clone();
        let pelvis = plant_feet(&legs, &mut world, &mut player_world, 0., view_step, ground);
        assert!((pelvis - expected).abs() < EPS);
        assert!((player_world.w_axis.y - expected).abs() < EPS);
        let ankle = |name: &str| player_world.transform_point3(pos(world[index[name]])).y;
        assert!((ankle("ankle_l") - expected - 3.).abs() < EPS);
        assert!((ankle("ankle_r") - expected - 4.5).abs() < EPS);
    }
}

#[test]
fn foot_ik_ignores_misses_and_out_of_range_hits() {
    let (parents, index, mut world) = leg_skeleton();
    let legs = legs(&parents, &index);
    let before = world.clone();
    let mut player_world = SOURCE_TO_WORLD_MAT;
    plant_feet(&legs, &mut world, &mut player_world, 0.0, -8., |c| {
        (c.z < 0.0).then_some(-90.0)
    });
    assert!(player_world.abs_diff_eq(SOURCE_TO_WORLD_MAT, 1e-6));
    assert!(
        world
            .iter()
            .zip(&before)
            .all(|(a, b)| a.abs_diff_eq(*b, 1e-6))
    );
}

#[test]
fn foot_ik_reports_applied_pelvis_offset_for_ragdoll_handoff() {
    let (parents, index, mut world) = leg_skeleton();
    let legs = legs(&parents, &index);
    let mut player_world = SOURCE_TO_WORLD_MAT;
    let ground = |column: Vec3| Some(if column.z < 0.0 { -6.0 } else { 2.0 });
    let pelvis = plant_feet(&legs, &mut world, &mut player_world, 0.0, 0.0, ground);
    assert!((pelvis + 6.0).abs() < EPS, "reported pelvis drop: {pelvis}");
    assert!(
        (player_world.w_axis.y - pelvis).abs() < EPS,
        "matches the rendered root"
    );

    let mut untouched = SOURCE_TO_WORLD_MAT;
    let none = plant_feet(&[None, None], &mut world, &mut untouched, 0.0, 0.0, |_| {
        Some(-6.0)
    });
    assert!(none.abs() < EPS && untouched.abs_diff_eq(SOURCE_TO_WORLD_MAT, 1e-6));
}

#[test]
fn ragdoll_handoff_pelvis_offset_defaults_to_zero_without_live_state() {
    let mut manager = super::PlayerAnimManager::new();
    manager.record_live_pelvis_offset("ghost", 64.0, -8.0);
    assert!(manager.last_live_pelvis_offset("ghost", 64.0, 64.0).abs() < EPS);
}
