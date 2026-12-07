mod derive;
#[cfg(test)]
mod tests;

pub use derive::derive_analysis_insights;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AnalysisInsights {
    pub round_economy: Vec<RoundEconomyInsight>,
    pub player_utility: Vec<PlayerUtilityInsight>,
    pub matchups: Vec<PlayerMatchupInsight>,
    pub availability: AnalysisInsightAvailability,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RoundEconomyInsight {
    pub round: u32,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub freeze_end_tick: Option<u64>,
    pub team_equipment: Vec<crate::TeamEquipmentInsight>,
    pub teams: Vec<TeamPurchaseInsight>,
    pub unattributed_purchase_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TeamPurchaseInsight {
    pub team: String,
    pub purchase_count: u32,
    pub items: Vec<CountedItem>,
    /// Only present when every decoded purchase for this team carried an
    /// explicit non-negative price. No static price table is used.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub spend: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CountedItem {
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerUtilityInsight {
    pub player_id: String,
    pub throws: u32,
    pub detonations: u32,
    pub items: Vec<CountedItem>,
    pub damage: u32,
    pub damage_events: u32,
    pub flash_events: u32,
    pub players_flashed: u32,
    /// Absent when at least one decoded blind event omitted its duration.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub flash_duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerMatchupInsight {
    pub player_id: String,
    pub opponent_id: String,
    pub kills: u32,
    pub deaths: u32,
    pub headshot_kills: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
    pub damage_events: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AnalysisInsightAvailability {
    pub purchase_events: InsightCapability,
    pub purchase_spend: InsightCapability,
    pub utility_events: InsightCapability,
    pub utility_damage: InsightCapability,
    pub flash_effects: InsightCapability,
    pub matchups: InsightCapability,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct InsightCapability {
    pub available: bool,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub reason: Option<String>,
}

impl InsightCapability {
    pub(super) fn available() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }

    pub(super) fn unavailable(reason: &str) -> Self {
        Self {
            available: false,
            reason: Some(reason.to_owned()),
        }
    }
}
