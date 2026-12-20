use source2_demo::prelude::{Context, Entity, EntityField, FieldValue};

const CELL_WIDTH: f64 = 512.0;
// The packed skeleton origin uses even cell indices in current CS2 demos:
// e.g. 30 * 512 - 16384 + 856.03125 = -167.96875 in Mirage.
const MAX_CELL_OFFSET: f64 = 1024.0;
const MAX_COORDINATE: f64 = 16_384.0;

pub(crate) fn exact_handle(context: &Context, handle: u32) -> Option<&Entity> {
    if handle == 0 || handle == u32::MAX {
        return None;
    }
    let entity = context.entities().get_by_handle(handle as usize).ok()?;
    (entity.handle() == handle).then_some(entity)
}

// QAnglePrecise omits exact zero axes. The other components are offset by
// half a turn in source2-demo's unsigned 20-bit representation.
pub(crate) fn precise_angle(value: f32) -> f32 {
    if value == 0.0 { 0.0 } else { value - 180.0 }
}

/// Read only the six packed origin fields for per-packet motion sampling.
#[allow(
    clippy::cast_possible_truncation,
    reason = "recorded positions are bounded Source coordinates"
)]
pub(crate) fn skeleton_position(entity: &Entity) -> Option<[f32; 3]> {
    macro_rules! axis {
        ($name:literal) => {
            entity
                .get_property(concat!(
                    "CBodyComponent.m_skeletonInstance.m_vecOrigin.m_",
                    $name
                ))
                .ok()?
        };
    }
    let position = reconstruct_cell_position(
        [
            unsigned(axis!("cellX"))?,
            unsigned(axis!("cellY"))?,
            unsigned(axis!("cellZ"))?,
        ],
        [
            float(axis!("vecX"))?,
            float(axis!("vecY"))?,
            float(axis!("vecZ"))?,
        ],
    )?;
    Some(position.map(|v| v as f32))
}

pub(crate) fn pawn_position(fields: &[EntityField<'_>]) -> Option<[f64; 3]> {
    if let Some(position) = field(
        fields,
        &["m_vecAbsOrigin", "m_vecOrigin"],
        &[".m_vecAbsOrigin", ".m_vecOrigin"],
    )
    .and_then(vector3)
    {
        let position = position.map(f64::from);
        if position.iter().all(|value| value.is_finite()) {
            return Some(position);
        }
    }

    let cells = [
        body_axis(fields, "m_cellX").and_then(unsigned)?,
        body_axis(fields, "m_cellY").and_then(unsigned)?,
        body_axis(fields, "m_cellZ").and_then(unsigned)?,
    ];
    let offsets = [
        body_axis(fields, "m_vecX").and_then(float)?,
        body_axis(fields, "m_vecY").and_then(float)?,
        body_axis(fields, "m_vecZ").and_then(float)?,
    ];
    reconstruct_cell_position(cells, offsets)
}

pub(crate) fn reconstruct_cell_position(cells: [u64; 3], offsets: [f64; 3]) -> Option<[f64; 3]> {
    let mut position = [0.0; 3];
    for index in 0..3 {
        if cells[index] > 63
            || !offsets[index].is_finite()
            || !(0.0..=MAX_CELL_OFFSET).contains(&offsets[index])
        {
            return None;
        }
        let cell = u32::try_from(cells[index]).expect("validated cell fits in u32");
        position[index] = f64::from(cell) * CELL_WIDTH - MAX_COORDINATE + offsets[index];
        if !(-MAX_COORDINATE..=MAX_COORDINATE).contains(&position[index]) {
            return None;
        }
    }
    Some(position)
}

fn body_axis<'a>(fields: &'a [EntityField<'a>], leaf: &str) -> Option<&'a FieldValue> {
    let exact = [
        format!("CBodyComponentBaseAnimGraph.{leaf}"),
        format!("CBodyComponent.{leaf}"),
        leaf.to_owned(),
    ];
    let exact = exact.iter().map(String::as_str).collect::<Vec<_>>();
    if let Some(value) = field(fields, &exact, &[]) {
        return Some(value);
    }
    unique_field(fields, |name| {
        name.ends_with(&format!(".{leaf}")) && name.contains("BodyComponent")
    })
}

fn field<'a>(
    fields: &'a [EntityField<'a>],
    exact: &[&str],
    suffixes: &[&str],
) -> Option<&'a FieldValue> {
    for name in exact {
        if let Some(value) = unique_field(fields, |candidate| candidate == *name) {
            return Some(value);
        }
    }
    unique_field(fields, |name| {
        suffixes.iter().any(|suffix| name.ends_with(suffix))
    })
}

fn unique_field<'a>(
    fields: &'a [EntityField<'a>],
    predicate: impl Fn(&str) -> bool,
) -> Option<&'a FieldValue> {
    let mut matches = fields
        .iter()
        .filter(|entry| predicate(&entry.name))
        .filter_map(|entry| entry.value);
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

pub(crate) fn unsigned(value: &FieldValue) -> Option<u64> {
    match value {
        FieldValue::Unsigned8(value) => Some(u64::from(*value)),
        FieldValue::Unsigned16(value) => Some(u64::from(*value)),
        FieldValue::Unsigned32(value) => Some(u64::from(*value)),
        FieldValue::Unsigned64(value) => Some(*value),
        FieldValue::Signed8(value) => u64::try_from(*value).ok(),
        FieldValue::Signed16(value) => u64::try_from(*value).ok(),
        FieldValue::Signed32(value) => u64::try_from(*value).ok(),
        FieldValue::Signed64(value) => u64::try_from(*value).ok(),
        _ => None,
    }
}

fn float(value: &FieldValue) -> Option<f64> {
    match value {
        FieldValue::Float(value) => Some(f64::from(*value)),
        _ => None,
    }
}

pub(crate) fn vector3(value: &FieldValue) -> Option<[f32; 3]> {
    match value {
        FieldValue::Vector3D(value) => Some(*value),
        _ => None,
    }
}
