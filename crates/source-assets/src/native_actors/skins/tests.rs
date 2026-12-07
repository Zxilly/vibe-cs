//! Synthetic kits built in code: no game bytes are involved.
use std::{collections::HashMap, sync::Mutex};

use super::{recipe::Value, *};
use crate::vtex::VtexLevel;

fn object<const N: usize>(fields: [(&str, Kv3Value); N]) -> Kv3Value {
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn list(values: impl IntoIterator<Item = Kv3Value>) -> Kv3Value {
    Kv3Value::Array(values.into_iter().collect())
}

fn string(value: &str) -> Kv3Value {
    Kv3Value::String(value.to_owned())
}

fn float(value: f32) -> Kv3Value {
    Kv3Value::Float(value.into())
}

fn named(name: &str, field: &str, value: Kv3Value) -> Kv3Value {
    object([("m_name", string(name)), (field, value)])
}

/// A compiled material with these parameters.
fn material(
    shader: &str,
    ints: &[(&str, i64)],
    floats: &[(&str, f32)],
    textures: &[(&str, &str)],
    strings: &[(&str, &str)],
) -> Kv3Value {
    object([
        ("m_shaderName", string(shader)),
        (
            "m_intParams",
            list(
                ints.iter()
                    .map(|&(name, value)| named(name, "m_nValue", Kv3Value::Integer(value))),
            ),
        ),
        (
            "m_floatParams",
            list(
                floats
                    .iter()
                    .map(|&(name, value)| named(name, "m_flValue", float(value))),
            ),
        ),
        (
            "m_textureParams",
            list(
                textures
                    .iter()
                    .map(|&(name, path)| named(name, "m_pValue", string(path))),
            ),
        ),
        (
            "m_stringAttributes",
            list(
                strings
                    .iter()
                    .map(|&(name, value)| named(name, "m_value", string(value))),
            ),
        ),
    ])
}

fn loose(name: &str, kind: &str, fields: Vec<(&str, Kv3Value)>) -> Kv3Value {
    let mut variable = vec![
        ("m_strName", string(name)),
        (
            "m_nVariableType",
            string(&format!("LOOSE_VARIABLE_TYPE_{kind}")),
        ),
    ];
    variable.extend(fields);
    Kv3Value::Object(
        variable
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn ranged(name: &str, value: f32, min: f32, max: f32) -> Kv3Value {
    loose(
        name,
        "FLOAT1",
        vec![
            ("m_bHasFloatBounds", Kv3Value::Bool(true)),
            ("m_flValueFloatX", float(value)),
            ("m_flValueFloatX_Min", float(min)),
            ("m_flValueFloatX_Max", float(max)),
        ],
    )
}

fn colour(name: &str, rgb: [i64; 3]) -> Kv3Value {
    loose(
        name,
        "COLOR4",
        vec![("m_cValueColor4", list(rgb.map(Kv3Value::Integer)))],
    )
}

fn container(alias: &str, kind: &str, extra: Vec<(&str, Kv3Value)>) -> Kv3Value {
    let mut fields = vec![
        ("m_strAlias", string(alias)),
        (
            "m_nCompositeMaterialInputContainerSourceType",
            string(&format!("CONTAINER_SOURCE_TYPE_{kind}")),
        ),
    ];
    fields.extend(extra);
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn mutator(kind: &str, fields: Vec<(&str, Kv3Value)>) -> Kv3Value {
    let mut all = vec![(
        "m_nMutatorCommandType",
        string(&format!("COMP_MAT_PROPERTY_MUTATOR_{kind}")),
    )];
    all.extend(fields);
    Kv3Value::Object(
        all.into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn equals(container: &str, variable: &str, value: &str) -> Kv3Value {
    list([object([
        (
            "m_nMutatorCondition",
            string("COMP_MAT_MUTATOR_CONDITION_INPUT_CONTAINER_VALUE_EQUALS"),
        ),
        ("m_strMutatorConditionContainerName", string(container)),
        ("m_strMutatorConditionContainerVarName", string(variable)),
        ("m_strMutatorConditionContainerVarValue", string(value)),
    ])])
}

fn copy_keys(from: &str) -> Kv3Value {
    mutator(
        "COPY_MATCHING_KEYS",
        vec![("m_strCopyMatchingKeys_InputContainerSrc", string(from))],
    )
}

fn filter(kind: &str, subject: &str, pass: bool) -> Kv3Value {
    object([
        (
            "m_nCompositeMaterialMatchFilterType",
            string(&format!("MATCH_FILTER_MATERIAL_{kind}")),
        ),
        ("m_strMatchFilter", string(subject)),
        ("m_bPassWhenTrue", Kv3Value::Bool(pass)),
    ])
}

fn document(procedures: Vec<Kv3Value>) -> Kv3Value {
    object([(
        "m_Points",
        list([object([(
            "m_vecCompositeMaterialAssemblyProcedures",
            list(procedures),
        )])]),
    )])
}

/// The shared procedure that legacy kits include, as the game lays it out:
/// it reaches weapon bodies but not sticker gaps, rolls the wear placement and
/// generates the colour from the paint, the body's inputs, the econ instance
/// and the rolled grunge and wear placement.
fn shared_procedure(extra_instructions: Vec<Kv3Value>) -> Kv3Value {
    let mut instructions = vec![
        copy_keys("composite_inputs"),
        copy_keys("econ_instance"),
        copy_keys("exposed_params"),
        copy_keys("grunge_wear"),
        mutator(
            "COPY_PROPERTY",
            vec![
                ("m_strCopyProperty_InputContainerSrc", string("paint")),
                (
                    "m_strCopyProperty_InputContainerProperty",
                    string("g_tMasks"),
                ),
                ("m_strCopyProperty_TargetProperty", string("g_tMasks")),
                (
                    "m_vecConditions",
                    equals("override_vars", "g_bOverrideMasks", "true"),
                ),
            ],
        ),
    ];
    instructions.extend(extra_instructions);
    object([
        (
            "m_vecMatchFilters",
            list([
                filter("ATTRIBUTE_EXISTS", "composite_inputs", true),
                filter("NAME_SUBSTR", "sticker_gaps", false),
            ]),
        ),
        (
            "m_vecCompositeInputContainers",
            list([
                container("target", "TARGET_MATERIAL", vec![]),
                container(
                    "composite_inputs",
                    "MATERIAL_FROM_TARGET_ATTR",
                    vec![("m_strAttrName", string("composite_inputs"))],
                ),
                container(
                    "paint",
                    "SPECIFIC_MATERIAL",
                    vec![("m_strSpecificContainerMaterial", string("placeholder.vmat"))],
                ),
                container(
                    "econ_instance",
                    "LOOSE_VARIABLES",
                    vec![(
                        "m_vecLooseVariables",
                        list([ranged("g_flWearAmount", 0.0, 0.0, 1.0)]),
                    )],
                ),
                container(
                    "grunge_wear",
                    "LOOSE_VARIABLES",
                    vec![(
                        "m_vecLooseVariables",
                        list([
                            ranged("g_flWearTexCoordScale", 1.6, 1.6, 1.8),
                            ranged("g_flGrungeTexCoordRotation", 0.0, 0.0, 360.0),
                        ]),
                    )],
                ),
            ]),
        ),
        (
            "m_vecPropertyMutators",
            list([
                mutator(
                    "CONDITIONAL_MUTATORS",
                    vec![(
                        "m_vecConditionalMutators",
                        list([mutator(
                            "RANDOM_ROLL_INPUT_VARIABLES",
                            vec![(
                                "m_vecRandomRollInputVars_InputVarsToRoll",
                                list(
                                    [
                                        "grunge_wear.g_flWearTexCoordScale.x",
                                        "grunge_wear.g_flGrungeTexCoordRotation.x",
                                        "exposed_params.g_vPatternTexCoordOffset.xy",
                                    ]
                                    .map(string),
                                ),
                            )],
                        )]),
                    )],
                ),
                mutator(
                    "GENERATE_TEXTURE",
                    vec![
                        ("m_strGenerateTexture_TargetParam", string("g_tColor")),
                        ("m_strGenerateTexture_InitialContainer", string("paint")),
                        ("m_vecTexGenInstructions", list(instructions)),
                    ],
                ),
            ]),
        ),
    ])
}

/// A kit's own procedure: it includes the shared one and names its paint and
/// exposed variables.
fn kit_procedure(paint: &str, exposed: Vec<Kv3Value>, extra: Vec<Kv3Value>) -> Kv3Value {
    let mut containers = vec![
        container(
            "paint",
            "SPECIFIC_MATERIAL",
            vec![("m_strSpecificContainerMaterial", string(paint))],
        ),
        container(
            "exposed_params",
            "LOOSE_VARIABLES",
            vec![("m_vecLooseVariables", list(exposed))],
        ),
    ];
    containers.extend(extra);
    object([
        (
            "m_vecMatchFilters",
            list([filter("ATTRIBUTE_EXISTS", "composite_inputs", true)]),
        ),
        ("m_vecCompMatIncludes", list([string("shared.vcompmat")])),
        ("m_vecCompositeInputContainers", list(containers)),
    ])
}

#[derive(Default)]
struct Fixture {
    documents: HashMap<String, Kv3Value>,
    images: HashMap<String, (u32, Vec<u8>)>,
    /// `(name, min_edge)` of every texture read.
    reads: Mutex<Vec<(String, u32)>>,
}

impl Source for Fixture {
    fn data(&self, name: &str) -> Result<Option<Kv3Value>> {
        Ok(self.documents.get(name).cloned())
    }

    fn texture(&self, name: &str, min_edge: u32) -> Result<Image> {
        self.reads.lock().unwrap().push((name.to_owned(), min_edge));
        let (edge, texels) = self
            .images
            .get(name)
            .cloned()
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))?;
        Ok(Image::rgba8(edge, edge, texels))
    }
}

const BODY: &str = "weapons/body.vmat";

fn solid(texel: [u8; 4]) -> (u32, Vec<u8>) {
    (1, texel.to_vec())
}

/// Sixteen different texels, row major.
fn pattern_texels() -> Vec<u8> {
    (0..16_u8)
        .flat_map(|index| [index * 16, 255 - index * 16, index * 8, 255])
        .collect()
}

/// A body with composite inputs and a custom paint kit `kit.vcompmat` that
/// includes the shared procedure. Wear keeps all paint and grunge is white.
fn fixture(paint_ints: &[(&str, i64)], exposed: Vec<Kv3Value>) -> Fixture {
    let mut fixture = Fixture::default();
    let documents = [
        (
            BODY,
            material(
                "csgo_weapon.vfx",
                &[],
                &[],
                &[("g_tColor", "body_color")],
                &[("composite_inputs", "weapons/inputs.vmat")],
            ),
        ),
        (
            "weapons/inputs.vmat",
            material(
                "csgo_composite_inputs.vfx",
                &[],
                &[("g_flUvScale1", 0.5), ("g_flWeaponLength1", 64.0)],
                &[
                    ("g_tColor", "base"),
                    ("g_tMetalness", "metal"),
                    ("g_tMasks", "masks"),
                    ("g_tPosition", "position"),
                ],
                &[],
            ),
        ),
        ("shared.vcompmat", document(vec![shared_procedure(vec![])])),
        (
            "kit.vcompmat",
            document(vec![kit_procedure("paint.vmat", exposed, vec![])]),
        ),
        (
            "paint.vmat",
            material(
                "csgo_customweapon.vfx",
                paint_ints,
                &[
                    ("g_flPaintMetalness", 0.4),
                    ("g_flPaintRoughness", 0.6),
                    ("g_flPatternTexCoordScale", 1.0),
                ],
                &[
                    ("g_tColor", "default_color"),
                    ("g_tPattern", "pattern"),
                    ("g_tWear", "wear"),
                    ("g_tGrunge", "grunge"),
                    ("g_tMasks", "paint_masks"),
                ],
                &[],
            ),
        ),
    ];
    for (name, document) in documents {
        fixture.documents.insert(name.to_owned(), document);
    }
    for (name, image) in [
        ("base", solid([100, 100, 100, 255])),
        ("metal", solid([0, 255, 0, 255])),
        ("masks", solid([0, 0, 0, 255])),
        ("paint_masks", solid([255, 0, 0, 255])),
        ("position", solid([0, 0, 0, 255])),
        ("pattern", (4, pattern_texels())),
        ("wear", solid([0, 0, 0, 255])),
        ("grunge", solid([255, 255, 255, 255])),
    ] {
        fixture.images.insert(name.to_owned(), image);
    }
    fixture
}

const KIT: PaintKit<'static> = PaintKit {
    name: "kit",
    composite_material_path: Some("kit.vcompmat"),
    wear_remap_min: 0.0,
    wear_remap_max: 1.0,
};

fn baked(fixture: &Fixture, kit: &PaintKit<'_>, seed: u32, wear: f32, edge: u32) -> PaintBake {
    bake(fixture, BODY, kit, seed, wear, edge)
        .unwrap()
        .expect("a reproduced style")
}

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
    assert_eq!(dirty.surface.unwrap()[..4], [153, 102, 255, 0]);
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

/// Adds an instruction to the end of the shared colour generation.
fn with_extra_instruction(fixture: &mut Fixture, instruction: Kv3Value) -> &mut Fixture {
    fixture.documents.insert(
        "shared.vcompmat".to_owned(),
        document(vec![shared_procedure(vec![instruction])]),
    );
    fixture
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
