use super::types::SurfaceMaterialKind;

#[test]
fn bullet_decals_route_surfaces_to_distinct_profiles() {
    assert_eq!(SurfaceMaterialKind::Concrete.decal_slot(), 0.0);
    assert_eq!(SurfaceMaterialKind::Wood.decal_slot(), 1.0);
    assert_eq!(SurfaceMaterialKind::Metal.decal_slot(), 2.0);
    assert_eq!(SurfaceMaterialKind::Glass.decal_slot(), 6.0);
    assert_eq!(SurfaceMaterialKind::Dirt.decal_slot(), 0.0);
}
