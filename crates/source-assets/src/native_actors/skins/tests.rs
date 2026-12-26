//! Synthetic kits built in code: no game bytes are involved.

mod pipeline;
mod styles;

use std::{collections::HashMap, sync::Mutex};

use super::{recipe::Value, *};

#[test]
fn worker_distinguishes_absent_materials_from_read_failures() {
    let package = ActorPackage::Reader(|path| match path {
        "materials/optional.vcompmat_c" => Err(SourceAssetError::EntryNotFound(path.into())),
        "materials/broken.vmat_c" => Err(SourceAssetError::EntryOutOfBounds { path: path.into() }),
        _ => panic!("unexpected material path {path}"),
    });
    assert!(
        package
            .data("Materials/Optional.vcompmat")
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        package.data("materials/broken.vmat"),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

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

/// Adds an instruction to the end of the shared colour generation.
fn with_extra_instruction(fixture: &mut Fixture, instruction: Kv3Value) -> &mut Fixture {
    fixture.documents.insert(
        "shared.vcompmat".to_owned(),
        document(vec![shared_procedure(vec![instruction])]),
    );
    fixture
}
