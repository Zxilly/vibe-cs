use super::*;
use crate::vtex::VtexLevel;

#[test]
fn the_seed_rolls_only_the_listed_variables_within_their_bounds() {
    let exposed = vec![
        loose(
            "g_vPatternTexCoordOffset",
            "FLOAT2",
            vec![
                ("m_bHasFloatBounds", Kv3Value::Bool(true)),
                ("m_flValueFloatX_Min", float(0.2)),
                ("m_flValueFloatX_Max", float(0.3)),
                ("m_flValueFloatY_Min", float(-1.0)),
                ("m_flValueFloatY_Max", float(-0.5)),
            ],
        ),
        // A slider's bounds, not a roll.
        ranged("g_flPatternTexCoordScale", 1.0, -10.0, 10.0),
    ];
    let fixture = fixture(&[("F_PAINT_STYLE", 1)], exposed);
    let params =
        |fixture: &Fixture, seed| colour_params(fixture, BODY, &KIT, seed).unwrap().unwrap();
    let first = params(&fixture, 1);
    let numbers = |params: &recipe::Params, name: &str| params[name].numbers().unwrap().to_vec();
    assert_eq!(numbers(&first, "g_flPatternTexCoordScale"), [1.0]);
    let offset = numbers(&first, "g_vPatternTexCoordOffset");
    assert!((0.2..=0.3).contains(&offset[0]) && (-1.0..=-0.5).contains(&offset[1]));
    let scale = numbers(&first, "g_flWearTexCoordScale")[0];
    assert!((1.6..=1.8).contains(&scale));
    // Deterministic per seed, different across seeds.
    assert_eq!(params(&fixture, 1), first);
    let second = params(&fixture, 2);
    assert_ne!(numbers(&second, "g_vPatternTexCoordOffset"), offset);
    assert_ne!(numbers(&second, "g_flWearTexCoordScale")[0], scale);
    // The body's inputs and the econ instance reach the generation too.
    assert_eq!(numbers(&first, "g_flUvScale1"), [0.5]);
    assert_eq!(first["g_tColor"], Value::Text("base".to_owned()));
}

#[test]
fn patterns_scale_by_the_body_and_spray_projects_through_its_position_map() {
    // Hydrographic: the pattern repeats twice as often on a body whose UV
    // scale is 2, and its texture is read with twice the texels.
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 1)],
        vec![
            colour("g_vColor0", [0, 0, 0]),
            colour("g_vColor1", [255, 255, 255]),
        ],
    );
    let inputs = material(
        "csgo_composite_inputs.vfx",
        &[],
        &[("g_flUvScale1", 2.0)],
        &[("g_tColor", "base"), ("g_tPosition", "position")],
        &[],
    );
    fixture
        .documents
        .insert("weapons/inputs.vmat".to_owned(), inputs);
    // A pattern whose red is the column: 0 on the left, 255 on the right.
    fixture.images.insert(
        "pattern".to_owned(),
        (2, vec![0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0]),
    );
    let bake = baked(&fixture, &KIT, 0, 0.0, 4);
    let reds = |bake: &PaintBake| (0..4).map(|x| bake.mips[0][x * 4]).collect::<Vec<_>>();
    // u = 1/8, 3/8, 5/8, 7/8 maps to 1/4, 3/4, 5/4, 7/4, the centres
    // of the left and right columns twice.
    assert_eq!(reds(&bake), [0, 255, 0, 255]);
    assert!(
        fixture
            .reads
            .lock()
            .unwrap()
            .contains(&("pattern".to_owned(), 8))
    );

    // Spray: the pattern is placed by the position map's length (green), so
    // with every texel at the same position the bake is uniform.
    fixture.documents.insert(
        "paint.vmat".to_owned(),
        material(
            "csgo_customweapon.vfx",
            &[("F_PAINT_STYLE", 2), ("g_bIgnoreWeaponSizeScale", 1)],
            &[],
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
        .insert("position".to_owned(), solid([0, 191, 128, 255]));
    let spray = baked(&fixture, &KIT, 0, 0.0, 4);
    assert!(reds(&spray).iter().all(|&red| red == reds(&spray)[0]));
}

#[test]
fn anodized_paint_colours_the_metal_where_the_red_mask_is_set() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 4)],
        vec![colour("g_vColor0", [255, 128, 0])],
    );
    fixture
        .images
        .insert("pattern".to_owned(), solid([0, 0, 0, 255]));
    fixture
        .images
        .insert("masks".to_owned(), solid([255, 0, 0, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0], [255, 128, 0, 102]);
    fixture
        .images
        .insert("masks".to_owned(), solid([0, 0, 0, 255]));
    assert_eq!(
        baked(&fixture, &KIT, 0, 0.0, 1).mips[0],
        [100, 100, 100, 255]
    );
}

#[test]
fn bodies_without_composite_inputs_and_unrelated_kits_bake_nothing() {
    let mut fixture = fixture(&[("F_PAINT_STYLE", 6)], vec![]);
    // Sticker gaps carry `composite_inputs` as a vector, not a material.
    let gaps = object([
        ("m_shaderName", string("csgo_weapon.vfx")),
        (
            "m_vectorAttributes",
            list([named(
                "composite_inputs",
                "m_value",
                list([0.0; 4].map(float)),
            )]),
        ),
    ]);
    fixture
        .documents
        .insert("sticker_gaps.vmat".to_owned(), gaps);
    assert_eq!(
        bake(&fixture, "sticker_gaps.vmat", &KIT, 0, 0.0, 4).unwrap(),
        None
    );

    // A kit whose composite material is not installed, and a glove kit whose
    // procedures want a different target.
    let missing = PaintKit {
        composite_material_path: None,
        name: "gone",
        ..KIT
    };
    assert_eq!(bake(&fixture, BODY, &missing, 0, 0.0, 4).unwrap(), None);
    let mut glove = shared_procedure(vec![]);
    let Kv3Value::Object(fields) = &mut glove else {
        panic!("procedure");
    };
    fields.insert(
        "m_vecMatchFilters".to_owned(),
        list([filter("ATTRIBUTE_EXISTS", "composite_target", true)]),
    );
    fixture
        .documents
        .insert("shared.vcompmat".to_owned(), document(vec![glove]));
    assert_eq!(bake(&fixture, BODY, &KIT, 0, 0.0, 4).unwrap(), None);
    assert!(fixture.reads.lock().unwrap().is_empty());
}

#[test]
fn legacy_kits_without_a_path_use_the_composite_material_named_after_them() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 6), ("g_bIgnoreWeaponSizeScale", 1)],
        vec![],
    );
    let document = fixture.documents["kit.vcompmat"].clone();
    fixture
        .documents
        .insert("weapons/paints/legacy/cu_kit.vcompmat".to_owned(), document);
    let legacy = PaintKit {
        name: "cu_kit",
        composite_material_path: None,
        ..KIT
    };
    assert!(bake(&fixture, BODY, &legacy, 0, 0.0, 2).unwrap().is_some());
}

#[test]
fn a_missing_texture_is_an_error_not_an_unreproduced_style() {
    let mut fixture = fixture(&[("F_PAINT_STYLE", 6)], vec![]);
    fixture.images.remove("pattern");
    assert!(matches!(
        bake(&fixture, BODY, &KIT, 0, 0.0, 4),
        Err(SourceAssetError::EntryNotFound(name)) if name == "pattern"
    ));
}

/// A compiled flat texture whose levels are given largest first.
fn flat_texture(format: u8, edge: u16, levels: &[Vec<u8>]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.extend_from_slice(&0_u16.to_le_bytes());
    data.extend_from_slice(&[0; 16]);
    for value in [edge, edge, 1] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(&[format, u8::try_from(levels.len()).unwrap()]);
    data.extend_from_slice(&[0; 12]);
    let length = u32::try_from(data.len()).unwrap();
    let mut resource = (28 + length).to_le_bytes().to_vec();
    for half in [12_u16, 1] {
        resource.extend_from_slice(&half.to_le_bytes());
    }
    for word in [8_u32, 1] {
        resource.extend_from_slice(&word.to_le_bytes());
    }
    resource.extend_from_slice(b"DATA");
    for word in [8, length] {
        resource.extend_from_slice(&word.to_le_bytes());
    }
    resource.extend_from_slice(&data);
    for level in levels.iter().rev() {
        resource.extend_from_slice(level);
    }
    resource
}

#[test]
fn reads_the_smallest_stored_level_that_covers_the_edge() {
    let levels = [
        vec![1; 8 * 8 * 4],
        vec![2; 4 * 4 * 4],
        vec![3; 2 * 2 * 4],
        vec![4; 4],
    ];
    let texture = flat_texture(4, 8, &levels);
    let level = |min_edge| crate::vtex::read_vtex_level(&texture, min_edge).unwrap();
    assert_eq!(
        level(3),
        VtexLevel {
            format: 4,
            width: 4,
            height: 4,
            data: levels[1].clone(),
        }
    );
    assert_eq!(level(4).width, 4);
    assert_eq!(level(1).data, levels[3]);
    // Nothing covers 16: the largest level.
    assert_eq!(level(16).width, 8);
    // Half-float positions are read as stored.
    let half = flat_texture(10, 1, &[vec![0; 8]]);
    assert_eq!(
        crate::vtex::read_vtex_level(&half, 1).unwrap().data.len(),
        8
    );
}

#[test]
fn plain_anodized_paint_is_its_first_colour_on_the_metal() {
    let mut fixture = fixture(
        &[("F_PAINT_STYLE", 3)],
        vec![
            colour("g_vColor0", [0, 64, 255]),
            colour("g_vColor1", [255, 0, 0]),
        ],
    );
    fixture.images.remove("pattern");
    fixture
        .images
        .insert("masks".to_owned(), solid([255, 255, 255, 255]));
    assert_eq!(baked(&fixture, &KIT, 0, 0.0, 1).mips[0], [0, 64, 255, 255]);
    assert!(
        !fixture
            .reads
            .lock()
            .unwrap()
            .iter()
            .any(|(name, _)| name == "pattern")
    );
}

#[test]
fn airbrushed_paint_runs_along_the_weapon_and_clamps_where_asked() {
    // Pattern red is the column: a gradient from 0 to 255 along u.
    let pattern = (0..4_u8)
        .flat_map(|row| (0..4_u8).map(move |column| (row, column)))
        .flat_map(|(_, column)| [column * 85, 0, 0, 255])
        .collect();
    let exposed = vec![
        colour("g_vColor0", [0, 0, 0]),
        colour("g_vColor1", [255, 255, 255]),
        // Authored horizontal placement is applied to the position field.
        loose(
            "g_vPatternTexCoordOffset",
            "FLOAT2",
            vec![("m_flValueFloatX", float(-0.7))],
        ),
    ];
    let mut fixture = fixture(
        &[
            ("F_PAINT_STYLE", 5),
            ("g_bIgnoreWeaponSizeScale", 1),
            ("g_nPatternTextureHorizontalSampling", 2),
        ],
        exposed,
    );
    fixture.images.insert("pattern".to_owned(), (4, pattern));
    fixture
        .images
        .insert("masks".to_owned(), solid([255, 0, 0, 255]));
    // Two texels along the weapon: near its start and past its end.
    let position = [[0, 0, 128, 255], [0, 255, 128, 255]]
        .into_iter()
        .flatten()
        .collect::<Vec<u8>>();
    let mut texels = position.clone();
    texels.extend(position);
    fixture.images.insert("position".to_owned(), (2, texels));
    let bake = baked(&fixture, &KIT, 0, 0.0, 2);
    let reds = [bake.mips[0][0], bake.mips[0][4]];
    // The start of the weapon reads the left of the pattern, the end the
    // right, clamped there instead of wrapping back to the left.
    assert!(reds[0] < 100 && reds[1] > 200, "{reds:?}");
    assert_eq!(bake.mips[0][3], 255);
}

#[test]
fn paint_bake_propagates_pearlescent_scale() {
    let fixture = fixture(
        &[("F_PAINT_STYLE", 6)],
        vec![loose(
            "g_flPearlescentScale",
            "FLOAT1",
            vec![("m_flValueFloatX", float(2.5))],
        )],
    );
    let bake = baked(&fixture, &KIT, 0, 0.0, 1);
    assert!((bake.pearlescent_scale - 2.5).abs() < 1e-6);
}
