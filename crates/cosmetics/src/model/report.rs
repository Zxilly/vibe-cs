use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{CosmeticField, CosmeticFieldValue, StablePlayerIdentity};

/// Bounded snapshot containing only explicitly inspected entity fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EntitySnapshot {
    /// Source 2 entity handle.
    pub handle: u32,
    /// Entity class name for diagnostics.
    pub class_name: String,
    /// Full serializer path to decoded value. Planning ignores every path not
    /// in the fixed identity/item/cosmetic allowlist.
    pub fields: BTreeMap<String, CosmeticFieldValue>,
}

/// Identity evidence used for a successful match.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MatchBasis {
    /// Item account ID matched.
    AccountId,
    /// Original-owner Steam64 halves matched.
    SteamId64,
    /// Both identifiers matched.
    Both,
}

/// One field replacement emitted by the pure planner.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlannedFieldRewrite {
    /// Typed cosmetic field.
    pub field: CosmeticField,
    /// Exact full serializer path.
    pub schema_path: String,
    /// Existing value.
    pub current: CosmeticFieldValue,
    /// Type-preserving replacement.
    pub replacement: CosmeticFieldValue,
}

/// Pure plan for one entity snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EntityRewritePlan {
    /// Index into `RewriteRequest::patches`, when matched.
    pub patch_index: Option<usize>,
    /// Stable identity evidence, when matched.
    pub match_basis: Option<MatchBasis>,
    /// Existing fields that can be rewritten without changing wire types.
    pub replacements: Vec<PlannedFieldRewrite>,
    /// Requested existing fields whose decoded wire type is incompatible.
    pub incompatible_fields: BTreeSet<CosmeticField>,
}

impl EntityRewritePlan {
    /// Whether a stable owner and optional item definition matched.
    pub const fn matched(&self) -> bool {
        self.patch_index.is_some()
    }
}

/// Hit count for one requested field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct FieldHit {
    /// Field represented by this count.
    pub field: CosmeticField,
    /// Number of existing field occurrences replaced in the stream.
    pub hits: u64,
}

/// Per-patch rewrite result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PatchRewriteReport {
    /// Request patch index.
    pub patch_index: usize,
    /// Distinct matching entity handles.
    pub matched_entities: u64,
    /// Counts for every field requested by the patch, including zero hits.
    pub field_hits: Vec<FieldHit>,
    /// Existing requested fields skipped due to an incompatible decoded type.
    pub incompatible_type_occurrences: u64,
}

impl PatchRewriteReport {
    /// Total rewritten field occurrences for this patch.
    pub fn total_hits(&self) -> u64 {
        self.field_hits
            .iter()
            .fold(0_u64, |total, hit| total.saturating_add(hit.hits))
    }
}

/// Backend counters returned before safe publication.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct BackendReport {
    /// Packet entity records examined.
    pub entity_updates: u64,
    /// Distinct entity handles examined.
    pub distinct_entities: u64,
    /// Per-patch result.
    pub patches: Vec<PatchRewriteReport>,
}

impl BackendReport {
    /// Total rewritten field occurrences.
    pub fn total_hits(&self) -> u64 {
        self.patches.iter().fold(0_u64, |total, patch| {
            total.saturating_add(patch.total_hits())
        })
    }
}

/// Successfully synchronized and atomically published rewrite result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RewriteReport {
    /// Canonical input path.
    pub input_path: PathBuf,
    /// Resolved final output path.
    pub output_path: PathBuf,
    /// Input bytes inspected.
    pub input_bytes: u64,
    /// Published output bytes.
    pub output_bytes: u64,
    /// Outer demo messages validated before rewriting.
    pub demo_messages: u64,
    /// Backend counters and per-patch field hits.
    pub rewrite: BackendReport,
}

/// One stable, editable inventory target observed in a demo.
///
/// Repeated entity handles with the same owner and item definition are
/// intentionally grouped because the writer targets that stable pair rather
/// than a transient Source 2 entity handle.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CosmeticInspectionItem {
    /// Stable owner identity accepted by [`super::CosmeticTarget`].
    pub owner: StablePlayerIdentity,
    /// Stable weapon/item definition identifier.
    pub item_definition_index: u16,
    /// Identity evidence found in the allow-listed item fields.
    pub match_basis: MatchBasis,
    /// Entity handles that represented this target during the demo.
    pub entity_handles: Vec<u32>,
    /// Entity class names retained for diagnostics only.
    pub class_names: Vec<String>,
    /// Existing fallback paint kit, when consistently decoded.
    pub paint_kit: Option<u32>,
    /// Existing fallback seed, when consistently decoded.
    pub seed: Option<u32>,
    /// Existing fallback wear, when consistently decoded.
    pub wear: Option<f32>,
    /// Existing fallback `StatTrak` value, when consistently decoded.
    pub stat_trak: Option<u32>,
    /// Allow-listed fields that existed with an unsupported wire type.
    pub incompatible_fields: BTreeSet<CosmeticField>,
    /// Allow-listed fields whose values differed across grouped handles.
    pub conflicting_fields: BTreeSet<CosmeticField>,
}

/// Bounded, read-only cosmetic inventory inspection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CosmeticInspectionReport {
    /// Canonical input path.
    pub input_path: PathBuf,
    /// Input bytes inspected.
    pub input_bytes: u64,
    /// Outer demo messages examined.
    pub demo_messages: u64,
    /// Packet entity records examined.
    pub entity_updates: u64,
    /// Distinct entity handles examined.
    pub distinct_entities: u64,
    /// Stable editable targets in deterministic owner/item order.
    pub items: Vec<CosmeticInspectionItem>,
}
