use super::*;

#[test]
fn custom_paint_is_its_pattern_in_texture_space() {
    let fixture = fixture(
        &[("F_PAINT_STYLE", 6), ("g_bIgnoreWeaponSizeScale", 1)],
        vec![],
    );
    let bake = baked(&fixture, &KIT, 7, 0.0, 4);
    let pattern = pattern_texels();
    for texel in 0..16 {
        let at = texel * 4;
        assert_eq!(
            bake.mips[0][at..at + 3],
            pattern[at..at + 3],
            "texel {texel}"
        );
        // Paint metalness, not the pattern's alpha.
        assert_eq!(bake.mips[0][at + 3], 102);
    }
    assert_eq!(
        bake.mips.iter().map(Vec::len).collect::<Vec<_>>(),
        [64, 16, 4]
    );
    // Colour mips average linear light before encoding back to sRGB.
    let mean = |level: &[u8], channel: usize| {
        level
            .iter()
            .skip(channel)
            .step_by(4)
            .map(|&value| texture::srgb_to_linear(f32::from(value) / 255.0))
            .sum::<f32>()
            / f32::from(u16::try_from(level.len() / 4).unwrap())
    };
    let expected = composite::byte(texture::linear_to_srgb(mean(&bake.mips[0], 0)));
    assert!(expected.abs_diff(bake.mips[2][0]) <= 1);
    assert!((mean(&bake.mips[1], 1) - mean(&bake.mips[0], 1)).abs() < 0.005);
}

#[test]
fn gunsmith_patinate_only_where_the_body_mask_is_set() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 8), ("g_bIgnoreWeaponSizeScale", 1)],
        vec![],
    );
    let paint = baked(&fixture, &KIT, 0, 0.0, 4);
    assert!(
        paint.mips[0]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|texel| texel[3] == 102)
    );
    fixture
        .images
        .insert("masks".to_owned(), solid([255, 0, 0, 255]));
    let patina = baked(&fixture, &KIT, 0, 0.0, 4);
    assert!(
        patina.mips[0]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|texel| texel[3] == 255)
    );
}

#[test]
fn worn_paint_shows_the_base_and_grunge_darkens_by_the_kit_s_wear() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 6), ("g_bIgnoreWeaponSizeScale", 1)],
        vec![],
    );
    fixture
        .images
        .insert("wear".to_owned(), solid([255, 255, 255, 255]));
    fixture
        .images
        .insert("grunge".to_owned(), solid([0, 0, 0, 255]));
    let worn = baked(&fixture, &KIT, 0, 0.0, 2);
    // The base colour and the base metalness (second channel, 255).
    assert_eq!(worn.mips[0][..4], [100, 100, 100, 255]);
    assert_eq!(worn.surface.unwrap()[..4], [0, 255, 255, 0]);
    fixture
        .images
        .insert("wear".to_owned(), solid([0, 0, 0, 255]));
    fixture
        .images
        .insert("pattern".to_owned(), solid([100, 100, 100, 255]));
    // Wear 1 is held to the kit's maximum of 0.5. In linear colour the
    // grunge takes 37.5%, before the shader's worn albedo curve.
    let kit = PaintKit {
        wear_remap_max: 0.5,
        ..KIT
    };
    let dirty = baked(&fixture, &kit, 0, 1.0, 2);
    assert_eq!(dirty.mips[0][..3], [83, 83, 83]);
    assert_eq!(dirty.surface.unwrap()[..4], [153, 102, 255, 255]);
}

#[test]
fn custom_paint_keeps_the_substrate_under_masked_pattern_areas() {
    let mut fixture = fixture(&[("F_PAINT_STYLE", 6)], vec![]);
    fixture
        .images
        .insert("pattern".to_owned(), solid([0, 0, 0, 191]));
    assert_eq!(
        baked(&fixture, &KIT, 0, 0.06, 1).mips[0],
        [100, 100, 100, 255]
    );
    fixture
        .images
        .insert("pattern".to_owned(), solid([0, 0, 0, 0]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.06, 1).mips[0], [0, 0, 0, 102]);
}

#[test]
fn case_hardening_replaces_the_authored_solid_colour_slot() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 0), ("F_CASE_HARDENING", 1)],
        vec![
            colour("g_vColor0", [60, 40, 20]),
            loose(
                "g_tCaseHardeningColorRamp",
                "RESOURCE_TEXTURE",
                vec![("m_strTextureRuntimeResourcePath", string("oxide"))],
            ),
        ],
    );
    fixture
        .images
        .insert("oxide".to_owned(), solid([15, 90, 240, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [60, 40, 20]);
    fixture
        .images
        .insert("masks".to_owned(), solid([255, 0, 0, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [15, 90, 240]);
}

#[test]
fn worn_case_hardening_scales_the_oxide_ramps_metalness() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 7), ("F_CASE_HARDENING", 1)],
        vec![loose(
            "g_tCaseHardeningColorRamp",
            "RESOURCE_TEXTURE",
            vec![("m_strTextureRuntimeResourcePath", string("oxide"))],
        )],
    );
    for (name, texel) in [
        ("oxide", [15, 90, 240, 128]),
        ("masks", [255, 0, 0, 255]),
        ("grunge", [0, 0, 0, 255]),
    ] {
        fixture.images.insert(name.to_owned(), solid(texel));
    }

    // With full AO/cavity and no scratches, the shader multiplies ramp
    // metalness by mix(1, sqrt(1 - 0.75 * wear), wear).
    for (wear, metalness) in [(0.0, 128), (0.5, 115), (1.0, 64)] {
        assert_eq!(baked(&fixture, &KIT, 0, wear, 1).mips[0][3], metalness);
    }
}

#[test]
fn overlays_follow_the_authored_body_colour_mask() {
    let mut fixture = fixture(
        &[
            ("F_PAINT_STYLE", 0),
            ("F_OVERLAY_TEXTURE", 1),
            ("F_OVERLAY_MASK", 2),
        ],
        vec![
            colour("g_vColor0", [0, 64, 200]),
            loose(
                "g_tOverlay",
                "RESOURCE_TEXTURE",
                vec![("m_strTextureRuntimeResourcePath", string("gold"))],
            ),
        ],
    );
    fixture
        .images
        .insert("gold".to_owned(), solid([220, 170, 20, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [0, 64, 200]);
    fixture
        .images
        .insert("masks".to_owned(), solid([255, 0, 0, 255]));
    assert_eq!(
        baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3],
        [220, 170, 20]
    );
}

#[test]
fn solid_paint_and_overlay_use_authored_resistance_to_wear() {
    let fixture = |durability| {
        let mut fixture = fixture(
            &[
                ("F_PAINT_STYLE", 0),
                ("F_OVERLAY_TEXTURE", 1),
                ("F_OVERLAY_MASK", 2),
            ],
            vec![
                loose(
                    "g_vPaintDurability",
                    "FLOAT4",
                    vec![("m_flValueFloatY", float(durability))],
                ),
                ranged("g_fOverlayDurability", 0.0, 0.0, 1.0),
                loose(
                    "g_tOverlay",
                    "RESOURCE_TEXTURE",
                    vec![("m_strTextureRuntimeResourcePath", string("overlay"))],
                ),
            ],
        );
        fixture
            .images
            .insert("overlay".to_owned(), solid([0, 0, 200, 255]));
        fixture
            .images
            .insert("masks".to_owned(), solid([255, 0, 0, 255]));
        fixture
            .images
            .insert("wear".to_owned(), solid([77, 0, 0, 255]));
        fixture
    };
    let normal = fixture(0.0);
    let resistant = fixture(1.0);
    assert_eq!(baked(&normal, &KIT, 0, 0.0, 1).mips[0][..3], [0, 0, 200]);
    assert_eq!(
        baked(&normal, &KIT, 0, 0.8, 1).mips[0][..3],
        [100, 100, 100]
    );
    assert!(baked(&resistant, &KIT, 0, 0.8, 1).mips[0][2] > 140);
}

#[test]
fn spray_with_the_all_masks_feature_also_paints_unmasked_parts() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 2), ("F_USE_ALL_MASKS", 1)],
        vec![colour("g_vColor0", [230, 44, 10])],
    );
    fixture
        .images
        .insert("pattern".to_owned(), solid([0, 0, 0, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [230, 44, 10]);
}

#[test]
fn spray_keeps_accent_mask_colours_where_the_body_mask_is_clear() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 2)],
        vec![
            colour("g_vColor0", [230, 44, 10]),
            colour("g_vColor2", [200, 20, 20]),
            colour("g_vColor3", [20, 20, 200]),
        ],
    );
    fixture
        .images
        .insert("pattern".to_owned(), solid([0, 0, 0, 255]));
    // Rear-sight style texel: only the G accent mask is set.
    fixture
        .images
        .insert("masks".to_owned(), solid([0, 255, 0, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [200, 20, 20]);
    fixture
        .images
        .insert("masks".to_owned(), solid([0, 0, 255, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [20, 20, 200]);
}

#[test]
fn multicolour_anodize_keeps_the_butterfly_grip_and_paints_its_inlay() {
    // The butterfly has a red blade, red + green inlays and blue-only
    // handles. The Ruby palette would tint the grips red if B enabled paint.
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 4)],
        vec![
            colour("g_vColor0", [234, 55, 87]),
            colour("g_vColor2", [144, 52, 15]),
            colour("g_vColor3", [186, 37, 67]),
        ],
    );
    fixture
        .images
        .insert("base".to_owned(), solid([61, 61, 63, 255]));
    fixture
        .images
        .insert("pattern".to_owned(), solid([0, 0, 0, 255]));
    for (mask, expected) in [
        ([255, 0, 0, 0], [234, 55, 87, 255]),
        ([255, 255, 0, 0], [144, 52, 15, 255]),
        ([255, 0, 255, 0], [186, 37, 67, 255]),
        ([0, 0, 255, 0], [61, 61, 63, 255]),
        ([0, 255, 0, 0], [61, 61, 63, 255]),
    ] {
        fixture.images.insert("masks".to_owned(), solid(mask));
        assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0], expected);
    }
}

#[test]
fn multicolour_anodize_reads_blade_roughness_from_pattern_alpha_and_keeps_inlay_gloss() {
    let mut fixture = fixture(&[], vec![]);
    fixture.documents.insert(
        "paint.vmat".to_owned(),
        material(
            "csgo_customweapon.vfx",
            &[("F_PAINT_STYLE", 4)],
            &[("g_flPaintRoughness", 0.2)],
            &[
                ("g_tPattern", "pattern"),
                ("g_tWear", "wear"),
                ("g_tGrunge", "grunge"),
            ],
            &[],
        ),
    );
    fixture
        .images
        .insert("metal".to_owned(), solid([160, 8, 0, 255]));
    for (mask, alpha, roughness, metal, pearl) in [
        ([255, 0, 0, 0], 255, 51, 255, 255),
        ([255, 0, 0, 0], 64, 92, 255, 255),
        ([255, 255, 0, 0], 64, 51, 255, 255),
        ([255, 0, 255, 0], 64, 51, 255, 255),
        ([0, 0, 255, 0], 64, 160, 8, 0),
        ([255, 0, 0, 0], 191, 160, 8, 0),
    ] {
        fixture.images.insert("masks".to_owned(), solid(mask));
        fixture
            .images
            .insert("pattern".to_owned(), solid([0, 0, 0, alpha]));
        let bake = baked(&fixture, &KIT, 0, 0.0, 1);
        assert_eq!(bake.mips[0][3], metal);
        assert_eq!(bake.surface.unwrap(), [roughness, metal, 255, pearl]);
    }
}

#[test]
fn solid_paint_picks_colours_by_the_masks_it_is_given() {
    let exposed = vec![
        colour("g_vColor0", [255, 0, 0]),
        colour("g_vColor1", [0, 0, 255]),
        colour("g_vColor2", [0, 255, 0]),
        colour("g_vColor3", [255, 255, 255]),
        loose(
            "g_bOverrideDefaultMasks",
            "BOOLEAN",
            vec![("m_bValueBoolean", Kv3Value::Bool(true))],
        ),
        loose(
            "g_tPaintByNumberMasks",
            "RESOURCE_TEXTURE",
            vec![("m_strTextureRuntimeResourcePath", string("pbn_masks"))],
        ),
    ];
    let mut fixture = fixture(&[], exposed);
    // The body's own masks select nothing: the base coat.
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [255, 0, 0]);

    // A template moves its paint-by-number masks over the body's when asked;
    // the switch is a boolean that the condition spells "1".
    let template = with_extra_instruction(
        &mut fixture,
        mutator(
            "COPY_PROPERTY",
            vec![
                (
                    "m_strCopyProperty_InputContainerSrc",
                    string("exposed_params"),
                ),
                (
                    "m_strCopyProperty_InputContainerProperty",
                    string("g_tPaintByNumberMasks"),
                ),
                ("m_strCopyProperty_TargetProperty", string("g_tMasks")),
                (
                    "m_vecConditions",
                    equals("exposed_params", "g_bOverrideDefaultMasks", "1"),
                ),
            ],
        ),
    );
    template
        .images
        .insert("pbn_masks".to_owned(), solid([255, 0, 0, 255]));
    assert_eq!(baked(template, &KIT, 0, 0.0, 1).mips[0][..3], [0, 0, 255]);
}

#[test]
fn legacy_kits_may_take_the_masks_of_their_paint() {
    let mut fixture = fixture(&[], vec![]);
    let override_vars = container(
        "override_vars",
        "LOOSE_VARIABLES",
        vec![(
            "m_vecLooseVariables",
            list([loose(
                "g_bOverrideMasks",
                "BOOLEAN",
                vec![("m_bValueBoolean", Kv3Value::Bool(true))],
            )]),
        )],
    );
    let procedure = kit_procedure(
        "paint.vmat",
        vec![colour("g_vColor1", [0, 0, 255])],
        vec![override_vars],
    );
    fixture
        .documents
        .insert("kit.vcompmat".to_owned(), document(vec![procedure]));
    // The paint's masks (red) pick colour 1 over the body's (none).
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0][..3], [0, 0, 255]);
}

#[test]
fn per_colour_paint_roughness_stands_in_for_a_missing_scalar() {
    use super::super::{
        composite::Recipe,
        recipe::{Params, Value},
    };
    // sp_tape_urban: F_ROUGHNESS_PER_COLOR 1, g_vPaintRoughness 0.6 x4 and
    // no g_flPaintRoughness, so the base weapon roughness must not show.
    let paint = |numbers: &[(&str, Vec<f32>)]| {
        let mut params: Params = ["g_tColor", "g_tWear", "g_tGrunge"]
            .into_iter()
            .map(|name| (name.to_owned(), Value::Text(name.to_owned())))
            .collect();
        for (name, values) in numbers {
            params.insert((*name).to_owned(), Value::Numbers(values.clone()));
        }
        Recipe::read(&recipe::BakeParams {
            colour: params,
            surface: None,
            target: Params::new(),
        })
        .ok()
        .flatten()
        .expect("a solid paint")
    };
    let scalar = paint(&[("g_flPaintRoughness", vec![0.6])]);
    let per_colour = paint(&[
        ("F_ROUGHNESS_PER_COLOR", vec![1.0]),
        ("g_vPaintRoughness", vec![0.6; 4]),
    ]);
    assert_eq!(per_colour, scalar);
    assert_ne!(paint(&[("g_vPaintRoughness", vec![0.6; 4])]), scalar);
}
