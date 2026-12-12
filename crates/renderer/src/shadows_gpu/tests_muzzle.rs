#[test]
fn shot_paths_do_not_submit_a_surrogate_point_light() {
    let world = include_str!("../fx_gpu/spawn_weapon.rs")
        .split_once("fn spawn_muzzle_fx(")
        .unwrap()
        .1
        .split_once("fn spawn_impact_fx(")
        .unwrap()
        .0;
    assert!(world.contains("spawn_brass_casing(ev)"));
    assert!(!world.contains("self.point_lights.push"));
    let stage = include_str!("../engine/vfx_stage.rs");
    assert!(!stage.contains("pov_muzzle_light("));
    assert!(!include_str!("types.rs").contains("fn muzzle_flash("));
}
