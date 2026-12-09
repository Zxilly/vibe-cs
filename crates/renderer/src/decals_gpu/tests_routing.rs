use super::types::SurfaceMaterialKind;

const DECALS_WGSL: &str = include_str!("../shaders/decals.wgsl");

#[test]
fn bullet_decals_use_only_cs2_vpk_concrete_wood_metal_slots() {
    assert_eq!(SurfaceMaterialKind::Concrete.decal_slot(), 0.0);
    assert_eq!(SurfaceMaterialKind::Wood.decal_slot(), 1.0);
    assert_eq!(SurfaceMaterialKind::Metal.decal_slot(), 2.0);
    assert_eq!(SurfaceMaterialKind::Glass.decal_slot(), 0.0);
    assert_eq!(SurfaceMaterialKind::Dirt.decal_slot(), 0.0);
    assert!(!DECALS_WGSL.contains("glass_star_crack"));
    assert!(!DECALS_WGSL.contains("dirt_soil_crater"));
    assert!(!DECALS_WGSL.contains("crater_rim_normal"));
}
