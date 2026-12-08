use super::types::SurfaceMaterialKind;

const DECALS_WGSL: &str = include_str!("../shaders/decals.wgsl");

#[test]
fn glass_and_dirt_bullet_decals_route_to_their_own_atlases() {
    assert_eq!(SurfaceMaterialKind::Glass.decal_slot(), 6.0);
    assert_eq!(SurfaceMaterialKind::Dirt.decal_slot(), 7.0);
    let start = DECALS_WGSL.find("fn sample_bullet_tex").expect("sample_bullet_tex");
    let body = &DECALS_WGSL[start..start + DECALS_WGSL[start..].find("\n}\n").unwrap()];
    let glass = body.find("slot == 6u").expect("glass slot routed");
    let dirt = body.find("slot == 7u").expect("dirt slot routed");
    let concrete = body.find("tex_concrete").expect("concrete fallback");
    assert!(glass < concrete && dirt < concrete, "glass/dirt must not fall through to concrete");
    assert!(body.contains("glass_star_crack"));
    assert!(body.contains("dirt_soil_crater"));
    assert!(!DECALS_WGSL.contains("0.78, 0.72, 0.64"), "dirt no longer tints concrete albedo");
}
