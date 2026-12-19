use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

use serde_json::{Map, Value};
use source2_demo::proto::CDemoFileInfo;
use uuid::Uuid;
use vibe_cs_domain::MatchAnalysis;

use crate::{
    DemoError, DemoResult, HighlightPolicy, ParseCancellation, ValidationLimits,
    demoparser_backend::analyze_fast,
};

mod aggregation;
mod identities;
#[cfg(test)]
mod tests;

pub(crate) use self::aggregation::{
    build_rounds_and_players, build_teams, collect_timeline_events, timeline_event,
};
pub(crate) use self::identities::spectator_slot_from_userid;

#[derive(Debug, Clone, Copy)]
pub struct DemoEngineConfig {
    pub validation: ValidationLimits,
    pub maximum_events: usize,
    pub highlights: HighlightPolicy,
}

impl Default for DemoEngineConfig {
    fn default() -> Self {
        Self {
            validation: ValidationLimits::default(),
            maximum_events: 500_000,
            highlights: HighlightPolicy::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DemoEngine {
    config: DemoEngineConfig,
}

impl Default for DemoEngine {
    fn default() -> Self {
        Self::new(DemoEngineConfig::default())
    }
}

impl DemoEngine {
    #[must_use]
    pub const fn new(config: DemoEngineConfig) -> Self {
        Self { config }
    }

    /// Validates and parses a demo on Tokio's blocking pool. The size limit is
    /// enforced before the file is allocated into memory.
    ///
    /// # Errors
    ///
    /// Returns an explicit validation, cancellation, metadata, or parser error;
    /// incomplete input is never replaced with synthetic match data.
    pub async fn analyze(
        &self,
        path: impl AsRef<Path>,
        demo_id: Uuid,
        cancellation: ParseCancellation,
    ) -> DemoResult<MatchAnalysis> {
        let path = path.as_ref().to_path_buf();
        let config = self.config;
        tokio::task::spawn_blocking(move || {
            crate::run_with_parser_stack(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    analyze_fast(&path, demo_id, config, &cancellation)
                }));
                match result {
                    Ok(result) => result,
                    Err(_) => Err(DemoError::ParserPanicked),
                }
            })
        })
        .await
        .map_err(|error| DemoError::Join(error.to_string()))?
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedEvent {
    pub(crate) sequence: u64,
    pub(crate) tick: u64,
    pub(crate) name: String,
    pub(crate) fields: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlayerIdentity {
    pub(crate) stable_id: String,
    pub(crate) name: String,
    pub(crate) spectator_slot: Option<u8>,
    pub(crate) spectator_slot_conflicted: bool,
}

pub(crate) type PlayerIdentities = HashMap<String, PlayerIdentity>;

pub(crate) fn verified_replay_metadata(replay_info: &CDemoFileInfo) -> DemoResult<(u32, f64, f64)> {
    let playback_ticks = replay_info.playback_ticks();
    let playback_time = f64::from(replay_info.playback_time());
    if playback_ticks <= 0 || !playback_time.is_finite() || playback_time <= 0.0 {
        return Err(DemoError::MetadataUnavailable("playback duration/ticks"));
    }
    let verified_total_ticks = u32::try_from(playback_ticks)
        .map_err(|_| DemoError::MetadataUnavailable("playback ticks"))?;
    let tick_rate = f64::from(playback_ticks) / playback_time;
    if !tick_rate.is_finite() || tick_rate <= 0.0 {
        return Err(DemoError::MetadataUnavailable("tick rate"));
    }
    Ok((verified_total_ticks, playback_time, tick_rate))
}
