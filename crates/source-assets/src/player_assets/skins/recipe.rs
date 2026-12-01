//! What a paint kit's composite material (`.vcompmat`) asks of the colour
//! texture it generates: the input containers, the variables the seed rolls,
//! and the parameters the `g_tColor` generation ends with.
//!
//! The layout follows the compiled `CCompositeMaterialEditorDoc`: assembly
//! procedures with match filters, input containers by alias (a specific
//! material, the material named by a target attribute, or loose variables),
//! and property mutators. Only the instructions of the `g_tColor`
//! `GENERATE_TEXTURE` mutator are followed, and of those only the three that
//! move parameters (`COPY_MATCHING_KEYS`, `COPY_PROPERTY`, `SET_VALUE`).
use std::collections::BTreeMap;

use crate::{Kv3Value, Result, SourceAssetError};

/// A material parameter or a loose variable.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Value {
    /// Integers, booleans (0 or 1), floats, vectors and colours (0..1).
    Numbers(Vec<f32>),
    /// A variable the seed may roll between bounds, per component.
    Ranged {
        value: Vec<f32>,
        min: Vec<f32>,
        max: Vec<f32>,
    },
    /// A resource path.
    Text(String),
}

impl Value {
    pub(super) fn numbers(&self) -> Option<&[f32]> {
        match self {
            Self::Numbers(value) | Self::Ranged { value, .. } => Some(value),
            Self::Text(_) => None,
        }
    }

    pub(super) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Whether a condition's expected value holds. Conditions spell switches
    /// as `"1"` or `"true"` whether the variable is an integer or a boolean.
    fn equals(&self, expected: &str) -> bool {
        if let Self::Text(text) = self {
            return text == expected;
        }
        let actual = self.numbers().and_then(|numbers| numbers.first().copied());
        let expected = match expected {
            "true" => Some(1.0),
            "false" => Some(0.0),
            other => other.parse::<f32>().ok(),
        };
        actual.is_some_and(|actual| Some(actual) == expected)
    }
}

pub(super) type Params = BTreeMap<String, Value>;

fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidKv3(message.into())
}

/// Items of an optional list member.
fn list<'a>(value: &'a Kv3Value, name: &str) -> Result<&'a [Kv3Value]> {
    value.get(name).map_or(Ok(&[]), Kv3Value::array)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "shader parameters are single precision"
)]
fn number(value: &Kv3Value) -> Result<f32> {
    match value {
        Kv3Value::Bool(flag) => Ok(f32::from(u8::from(*flag))),
        other => other.float().map(|value| value as f32),
    }
}

/// The parameters of a compiled material.
pub(super) fn material_params(material: &Kv3Value) -> Result<Params> {
    let mut params = Params::new();
    for (list_name, field) in [
        ("m_intParams", "m_nValue"),
        ("m_floatParams", "m_flValue"),
        ("m_vectorParams", "m_value"),
        ("m_textureParams", "m_pValue"),
    ] {
        for item in list(material, list_name)? {
            let name = item.field("m_name")?.string()?;
            let value = match item.field(field)? {
                Kv3Value::String(path) => Value::Text(path.clone()),
                Kv3Value::Array(items) => {
                    Value::Numbers(items.iter().map(number).collect::<Result<_>>()?)
                }
                other => Value::Numbers(vec![number(other)?]),
            };
            params.insert(name.to_owned(), value);
        }
    }
    Ok(params)
}

/// The names of every attribute of a compiled material.
pub(super) fn attribute_names(material: &Kv3Value) -> Result<Vec<&str>> {
    let mut names = Vec::new();
    for list_name in [
        "m_intAttributes",
        "m_floatAttributes",
        "m_vectorAttributes",
        "m_textureAttributes",
        "m_stringAttributes",
    ] {
        for item in list(material, list_name)? {
            names.push(item.field("m_name")?.string()?);
        }
    }
    Ok(names)
}

/// A string attribute of a compiled material, such as `composite_inputs`.
pub(super) fn string_attribute<'a>(material: &'a Kv3Value, name: &str) -> Result<Option<&'a str>> {
    for item in list(material, "m_stringAttributes")? {
        if item.field("m_name")?.string()? == name {
            return Ok(Some(item.field("m_value")?.string()?).filter(|value| !value.is_empty()));
        }
    }
    Ok(None)
}

/// Whether the match filters of a procedure let it act on the named material.
fn applies(procedure: &Kv3Value, material: &str, attributes: &[&str]) -> Result<bool> {
    for filter in list(procedure, "m_vecMatchFilters")? {
        let subject = filter.field("m_strMatchFilter")?.string()?;
        let matched = match filter
            .field("m_nCompositeMaterialMatchFilterType")?
            .string()?
        {
            "MATCH_FILTER_MATERIAL_ATTRIBUTE_EXISTS" => attributes.contains(&subject),
            "MATCH_FILTER_MATERIAL_NAME_SUBSTR" => material.contains(subject),
            _ => return Ok(false),
        };
        let pass_when_true = filter
            .get("m_bPassWhenTrue")
            .map_or(Ok(true), Kv3Value::boolean)?;
        if matched != pass_when_true {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A loose variable, or `None` for kinds the colour generation does not read
/// (materials, for one).
fn loose_variable(variable: &Kv3Value) -> Result<Option<Value>> {
    let kind = variable.field("m_nVariableType")?.string()?;
    let kind = kind.strip_prefix("LOOSE_VARIABLE_TYPE_").unwrap_or(kind);
    let components = match kind {
        "BOOLEAN" => {
            let flag = variable
                .get("m_bValueBoolean")
                .map_or(Ok(false), Kv3Value::boolean)?;
            return Ok(Some(Value::Numbers(vec![f32::from(u8::from(flag))])));
        }
        "INTEGER1" => {
            let value = variable.get("m_nValueIntX").map_or(Ok(0.0), number)?;
            return Ok(Some(Value::Numbers(vec![value])));
        }
        "COLOR4" => {
            let mut colour = variable
                .field("m_cValueColor4")?
                .array()?
                .iter()
                .map(|channel| number(channel).map(|channel| channel / 255.0))
                .collect::<Result<Vec<_>>>()?;
            colour.resize(4, 1.0);
            return Ok(Some(Value::Numbers(colour)));
        }
        "RESOURCE_TEXTURE" => {
            return Ok(variable
                .get("m_strTextureRuntimeResourcePath")
                .map(Kv3Value::string)
                .transpose()?
                .map(|path| Value::Text(path.to_owned())));
        }
        "FLOAT1" => 1,
        "FLOAT2" => 2,
        "FLOAT3" => 3,
        "FLOAT4" => 4,
        _ => return Ok(None),
    };
    let read = |suffix: &str| {
        (0..components)
            .map(|index| {
                let name = format!("m_flValueFloat{}{suffix}", ["X", "Y", "Z", "W"][index]);
                variable.get(&name).map_or(Ok(0.0), number)
            })
            .collect::<Result<Vec<_>>>()
    };
    let value = read("")?;
    let bounded = variable
        .get("m_bHasFloatBounds")
        .map_or(Ok(false), Kv3Value::boolean)?;
    Ok(Some(if bounded {
        Value::Ranged {
            value,
            min: read("_Min")?,
            max: read("_Max")?,
        }
    } else {
        Value::Numbers(value)
    }))
}

#[derive(Debug, Default)]
struct Container {
    /// The material of a specific-material container.
    material: Option<String>,
    variables: Params,
}

/// The applicable procedures of one composite material, merged.
#[derive(Debug, Default)]
pub(super) struct Composite {
    containers: BTreeMap<String, Container>,
    /// Each random-roll command starts a stream and lists its draws in order.
    rolls: Vec<Vec<String>>,
    /// The instructions of the `g_tColor` generation, and the container it
    /// starts from.
    colour: Option<(String, Vec<Kv3Value>)>,
}

impl Composite {
    /// Merges applicable procedures in include order. A later container of
    /// an alias replaces the material and the variables it names.
    pub(super) fn for_target(
        procedures: &[Kv3Value],
        material: &str,
        attributes: &[&str],
    ) -> Result<Self> {
        let mut composite = Self::default();
        for procedure in procedures {
            if !applies(procedure, material, attributes)? {
                continue;
            }
            for source in list(procedure, "m_vecCompositeInputContainers")? {
                let alias = source.field("m_strAlias")?.string()?;
                let container = composite.containers.entry(alias.to_owned()).or_default();
                if let Some(material) = source.get("m_strSpecificContainerMaterial") {
                    container.material = Some(material.string()?.to_owned());
                }
                for variable in list(source, "m_vecLooseVariables")? {
                    if let Some(value) = loose_variable(variable)? {
                        let name = variable.field("m_strName")?.string()?;
                        container.variables.insert(name.to_owned(), value);
                    }
                }
            }
            composite.read_mutators(list(procedure, "m_vecPropertyMutators")?)?;
        }
        Ok(composite)
    }

    fn read_mutators(&mut self, mutators: &[Kv3Value]) -> Result<()> {
        for mutator in mutators {
            match mutator.field("m_nMutatorCommandType")?.string()? {
                "COMP_MAT_PROPERTY_MUTATOR_RANDOM_ROLL_INPUT_VARIABLES" => {
                    self.rolls.push(
                        list(mutator, "m_vecRandomRollInputVars_InputVarsToRoll")?
                            .iter()
                            .map(|name| name.string().map(str::to_owned))
                            .collect::<Result<_>>()?,
                    );
                }
                "COMP_MAT_PROPERTY_MUTATOR_CONDITIONAL_MUTATORS" => {
                    self.read_mutators(list(mutator, "m_vecConditionalMutators")?)?;
                }
                "COMP_MAT_PROPERTY_MUTATOR_GENERATE_TEXTURE"
                    if mutator
                        .field("m_strGenerateTexture_TargetParam")?
                        .string()?
                        == "g_tColor" =>
                {
                    let initial = mutator
                        .field("m_strGenerateTexture_InitialContainer")?
                        .string()?;
                    let instructions = list(mutator, "m_vecTexGenInstructions")?.to_vec();
                    self.colour = Some((initial.to_owned(), instructions));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The material of the `paint` container.
    pub(super) fn paint_material(&self) -> Option<&str> {
        self.containers.get("paint")?.material.as_deref()
    }

    /// The parameters the colour texture is generated with. `materials` holds
    /// the parameters of the material containers by alias (`paint`,
    /// `composite_inputs`, `target`); loose containers come from the
    /// composite material, their listed variables rolled from `seed`.
    /// `None` when the composite material generates no colour texture.
    pub(super) fn colour_params(
        &self,
        materials: &BTreeMap<&str, Params>,
        seed: u32,
    ) -> Result<Option<Params>> {
        let Some((initial, instructions)) = &self.colour else {
            return Ok(None);
        };
        let mut containers: BTreeMap<&str, Params> = materials
            .iter()
            .map(|(alias, params)| (*alias, params.clone()))
            .collect();
        for (alias, container) in &self.containers {
            if container.material.is_none() && !materials.contains_key(alias.as_str()) {
                containers.insert(alias, container.variables.clone());
            }
        }
        self.roll(&mut containers, seed);
        let mut params = containers
            .get(initial.as_str())
            .cloned()
            .unwrap_or_default();
        for instruction in instructions {
            if !conditions_hold(instruction, &containers)? {
                continue;
            }
            match instruction.field("m_nMutatorCommandType")?.string()? {
                "COMP_MAT_PROPERTY_MUTATOR_COPY_MATCHING_KEYS" => {
                    // The compiled paint material leaves out the parameters its
                    // shader combination does not read, so which keys match
                    // cannot be told from it: every key is copied.
                    let source = instruction
                        .field("m_strCopyMatchingKeys_InputContainerSrc")?
                        .string()?;
                    if let Some(source) = containers.get(source) {
                        params.extend(
                            source
                                .iter()
                                .map(|(key, value)| (key.clone(), value.clone())),
                        );
                    }
                }
                "COMP_MAT_PROPERTY_MUTATOR_COPY_PROPERTY" => {
                    let source = instruction
                        .field("m_strCopyProperty_InputContainerSrc")?
                        .string()?;
                    let property = instruction
                        .field("m_strCopyProperty_InputContainerProperty")?
                        .string()?;
                    let target = instruction
                        .field("m_strCopyProperty_TargetProperty")?
                        .string()?;
                    if let Some(value) = containers
                        .get(source)
                        .and_then(|source| source.get(property))
                    {
                        params.insert(target.to_owned(), value.clone());
                    }
                }
                "COMP_MAT_PROPERTY_MUTATOR_SET_VALUE" => {
                    let variable = instruction.field("m_nSetValue_Value")?;
                    if let Some(value) = loose_variable(variable)? {
                        let name = variable.field("m_strName")?.string()?;
                        params.insert(name.to_owned(), value);
                    }
                }
                _ => {}
            }
        }
        Ok(Some(params))
    }

    fn roll(&self, containers: &mut BTreeMap<&str, Params>, seed: u32) {
        for rolls in &self.rolls {
            let mut random = PaintRandom::new(seed);
            for roll in rolls {
                let mut parts = roll.splitn(3, '.');
                let (Some(alias), Some(name)) = (parts.next(), parts.next()) else {
                    continue;
                };
                let components = parts.next().unwrap_or("x");
                let variable = containers
                    .get_mut(alias)
                    .and_then(|vars| vars.get_mut(name));
                let mut variable = variable;
                for (index, component) in ['x', 'y', 'z', 'w'].into_iter().enumerate() {
                    if components.contains(component) {
                        // Fixed or absent bounds still occupy their slot.
                        // For instance, knife Fade often defines only rotation.
                        let draw = random.draw();
                        if let Some(Value::Ranged { value, min, max }) = variable.as_deref_mut()
                            && index < value.len()
                        {
                            value[index] = min[index] + (max[index] - min[index]) * draw;
                        }
                    }
                }
            }
        }
    }
}

/// Whether every condition of a mutator holds.
fn conditions_hold(mutator: &Kv3Value, containers: &BTreeMap<&str, Params>) -> Result<bool> {
    for condition in list(mutator, "m_vecConditions")? {
        let variable = containers
            .get(
                condition
                    .field("m_strMutatorConditionContainerName")?
                    .string()?,
            )
            .and_then(|container| {
                condition
                    .get("m_strMutatorConditionContainerVarName")
                    .and_then(|name| name.string().ok())
                    .and_then(|name| container.get(name))
            });
        let holds = match condition.field("m_nMutatorCondition")?.string()? {
            "COMP_MAT_MUTATOR_CONDITION_INPUT_CONTAINER_VALUE_EXISTS" => variable.is_some(),
            "COMP_MAT_MUTATOR_CONDITION_INPUT_CONTAINER_VALUE_EQUALS" => {
                let expected = condition
                    .field("m_strMutatorConditionContainerVarValue")?
                    .string()?;
                variable.is_some_and(|value| value.equals(expected))
            }
            other => return Err(invalid(format!("unknown composite condition {other}"))),
        };
        let pass_when_true = condition
            .get("m_bPassWhenTrue")
            .map_or(Ok(true), Kv3Value::boolean)?;
        if holds != pass_when_true {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Shuffled Park–Miller stream used by the CS Fade seed calculator, with the
/// draw order supplied by the installed composite material.
struct PaintRandom {
    state: u32,
    previous: u32,
    table: [u32; 32],
}

impl PaintRandom {
    const MODULUS: u32 = 2_147_483_647;

    fn new(seed: u32) -> Self {
        let mut state = (seed % Self::MODULUS).max(1);
        for _ in 0..8 {
            state = Self::advance(state);
        }
        let mut table = [0; 32];
        for value in table.iter_mut().rev() {
            state = Self::advance(state);
            *value = state;
        }
        Self {
            state,
            previous: table[0],
            table,
        }
    }

    fn advance(state: u32) -> u32 {
        u32::try_from((16_807 * u64::from(state)) % u64::from(Self::MODULUS))
            .expect("the remainder fits in u32")
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "the paint parameter is f32"
    )]
    fn draw(&mut self) -> f32 {
        self.state = Self::advance(self.state);
        let index = (self.previous / (1 + (Self::MODULUS - 1) / 32)) as usize;
        self.previous = std::mem::replace(&mut self.table[index], self.state);
        (f64::from(self.previous) / f64::from(Self::MODULUS)).min(1.0 - 1.2e-7) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::PaintRandom;

    #[test]
    fn paint_stream_matches_reference_draws_and_aliases_seed_zero_to_one() {
        let mut zero = PaintRandom::new(0);
        let mut one = PaintRandom::new(1);
        for expected in [0.415_999_35_f32, 0.091_964_89, 0.756_410_5, 0.529_700_2] {
            assert_eq!(zero.draw().to_bits(), expected.to_bits());
            assert_eq!(one.draw().to_bits(), expected.to_bits());
        }
    }
}
