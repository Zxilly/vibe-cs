//! Entity lumps: what a map places that is not part of its world nodes, such as
//! its lights and props.
//!
//! Layout follows `ValveResourceFormat` `EntityLump.cs` and
//! `WorldLoader.ListMapEntities`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::BTreeMap;

use super::{AssetSource, LightingFallback, MapRenderReport, items};
use crate::{Kv3Value, Result, SourceAssetError};

/// One entity's key values. Shipped maps hold them typed in some lumps and as
/// text in others, and spell some keys in either case, so keys are read
/// regardless of case and values in whichever form they take.
#[derive(Debug, Default)]
pub(super) struct Entity(BTreeMap<String, Kv3Value>);

impl Entity {
    pub(super) fn new(values: &BTreeMap<String, Kv3Value>) -> Self {
        Self(
            values
                .iter()
                .map(|(key, value)| (key.to_ascii_lowercase(), value.clone()))
                .collect(),
        )
    }

    /// `key` in lower case, here and below.
    fn get(&self, key: &str) -> Option<&Kv3Value> {
        self.0.get(key)
    }

    /// Empty when the key is absent or does not hold text.
    pub(super) fn text(&self, key: &str) -> &str {
        match self.get(key) {
            Some(Kv3Value::String(value)) => value,
            _ => "",
        }
    }

    pub(super) fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub(super) fn class(&self) -> &str {
        self.text("classname")
    }

    /// A resource name. Some maps write theirs with backslashes, which no
    /// package entry has.
    pub(super) fn path(&self, key: &str) -> String {
        self.text(key).replace('\\', "/")
    }

    /// A number that single precision holds; a boolean counts as zero or one.
    pub(super) fn number(&self, key: &str) -> Option<f64> {
        number(self.get(key)?)
    }

    #[expect(
        clippy::float_cmp,
        reason = "fractional control point indices are invalid"
    )]
    pub(super) fn control_point_index(&self, key: &str) -> Option<u8> {
        let index = self.number(key)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let point = index as u8;
        (point < 64 && f64::from(point) == index).then_some(point)
    }

    pub(super) fn scalar(&self, key: &str, default: f32) -> f32 {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "number validates f32 range"
        )]
        self.number(key).map_or(default, |value| value as f32)
    }

    /// Direct-shadow slots of local lights in lightmap 8.2. Slot zero is the sun.
    pub(super) fn local_shadow_index(&self) -> Option<u8> {
        match self
            .number("bakedshadowindex")
            .or_else(|| self.number("bakelightindex"))?
        {
            1.0 => Some(1),
            2.0 => Some(2),
            3.0 => Some(3),
            _ => None,
        }
    }

    /// False when absent.
    pub(super) fn flag(&self, key: &str) -> bool {
        match self.get(key) {
            Some(Kv3Value::String(value)) if value.trim().eq_ignore_ascii_case("true") => true,
            _ => self.number(key).is_some_and(|value| value != 0.0),
        }
    }

    /// The first `N` numbers of an array, or of a text such as `"1 2 3"`. `None`
    /// when any of them is not one that single precision holds.
    pub(super) fn vector<const N: usize>(&self, key: &str) -> Option<[f32; N]> {
        let numbers = match self.get(key)? {
            Kv3Value::Array(values) => values.iter().map(number).collect::<Option<Vec<_>>>()?,
            Kv3Value::String(text) => text
                .split_whitespace()
                .map(|part| part.parse().ok().filter(|&value| fits(value)))
                .collect::<Option<Vec<_>>>()?,
            _ => return None,
        };
        let first = numbers.first_chunk::<N>()?;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "positions and colours are authored in single precision"
        )]
        let vector = first.map(|value| value as f32);
        Some(vector)
    }
}

fn number(value: &Kv3Value) -> Option<f64> {
    let number = match value {
        Kv3Value::Bool(value) => f64::from(u8::from(*value)),
        Kv3Value::String(text) => text.trim().parse().ok()?,
        other => other.float().ok()?,
    };
    fits(number).then_some(number)
}

/// Whether `value` is finite once narrowed, as everything read here ends up:
/// what is not would reach the scene as `null`.
fn fits(value: f64) -> bool {
    #[allow(clippy::cast_possible_truncation, reason = "the question asked")]
    let narrowed = value as f32;
    narrowed.is_finite()
}

/// The entities of the lumps `world` names, in their order. The child lumps
/// those name belong to templates that game logic spawns.
///
/// A lump that cannot be read is left out and noted in `report`, and an entity
/// whose key values cannot be is left out and counted there; the others stand.
/// Only a package fault fails.
pub(super) fn read(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    report: &mut MapRenderReport,
) -> Result<Vec<Entity>> {
    let mut entities = Vec::new();
    for name in items(world, "m_entityLumps")? {
        let keyed = match lump(source, name) {
            Ok(keyed) => keyed,
            Err(error) if error.is_package_fault() => return Err(error),
            Err(error) => {
                report
                    .lighting
                    .fallbacks
                    .insert(LightingFallback::Entities, error.to_string());
                continue;
            }
        };
        for entity in &keyed {
            let Some(values) = entity
                .get("keyValues3Data")
                .and_then(|data| data.get("values"))
            else {
                continue;
            };
            match values.object() {
                Ok(values) => entities.push(Entity::new(values)),
                Err(_) => report.unreadable_entities += 1,
            }
        }
    }
    Ok(entities)
}

/// The entities one lump lists.
fn lump(source: &mut impl AssetSource, name: &Kv3Value) -> Result<Vec<Kv3Value>> {
    let name = name.string()?.replace('\\', "/");
    let data = source
        .data(&name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))?;
    Ok(items(&data, "m_entityKeyValues")?.to_vec())
}
