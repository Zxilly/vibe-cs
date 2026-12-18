use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

use serde_json::{Map, Value};
use source2_demo::prelude::{DemoRunner, Parser};
use source2_demo::proto::CDemoFileInfo;
use uuid::Uuid;
use vibe_cs_domain::MatchAnalysis;

use crate::{
    DemoError, DemoResult, EntityReplayLimits, HighlightPolicy, ParseCancellation,
    ValidationLimits, classify_highlights_with_players,
    demoparser_backend::analyze_fast,
    entity_replay::{EntityReplayCapture, attach_entity_replay},
    validate_demo,
};

mod aggregation;
mod identities;
mod observer;
#[cfg(test)]
mod tests;

pub(crate) use self::aggregation::{
    build_rounds_and_players, build_teams, collect_timeline_events, timeline_event,
};
pub(crate) use self::identities::spectator_slot_from_userid;
use self::observer::{
    EventObserver, GameRulesRoundCapture, RoundRosterCapture, canonicalize_round_events,
    find_map_name,
};

#[derive(Debug, Clone, Copy)]
pub struct DemoEngineConfig {
    pub validation: ValidationLimits,
    pub maximum_events: usize,
    pub highlights: HighlightPolicy,
    pub entity_replay: EntityReplayLimits,
    pub backend: DemoParserBackend,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DemoParserBackend {
    #[default]
    Cooperative,
    Fast,
}

impl DemoParserBackend {
    pub fn from_environment_value(value: Option<&str>) -> Self {
        match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("cooperative") => Self::Cooperative,
            _ => Self::Fast,
        }
    }
}

impl Default for DemoEngineConfig {
    fn default() -> Self {
        Self {
            validation: ValidationLimits::default(),
            maximum_events: 500_000,
            highlights: HighlightPolicy::default(),
            entity_replay: EntityReplayLimits::default(),
            backend: DemoParserBackend::Cooperative,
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
            let result = catch_unwind(AssertUnwindSafe(|| {
                analyze_blocking(&path, demo_id, config, &cancellation)
            }));
            match result {
                Ok(result) => result,
                Err(_) => Err(DemoError::ParserPanicked),
            }
        })
        .await
        .map_err(|error| DemoError::Join(error.to_string()))?
    }

    /// Analyzes a demo using a newly generated application identifier.
    ///
    /// # Errors
    ///
    /// Returns the same validation and parsing errors as [`Self::analyze`].
    pub async fn analyze_new(
        &self,
        path: impl AsRef<Path>,
        cancellation: ParseCancellation,
    ) -> DemoResult<MatchAnalysis> {
        self.analyze(path, Uuid::new_v4(), cancellation).await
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

fn analyze_blocking(
    path: &Path,
    demo_id: Uuid,
    config: DemoEngineConfig,
    cancellation: &ParseCancellation,
) -> DemoResult<MatchAnalysis> {
    match config.backend {
        DemoParserBackend::Cooperative => {
            analyze_source2_blocking(path, demo_id, config, cancellation)
        }
        DemoParserBackend::Fast => analyze_fast(path, demo_id, config, cancellation),
    }
}

fn analyze_source2_blocking(
    path: &Path,
    demo_id: Uuid,
    config: DemoEngineConfig,
    cancellation: &ParseCancellation,
) -> DemoResult<MatchAnalysis> {
    let validated = validate_demo(path, config.validation, cancellation)?;
    cancellation.check()?;
    let bytes =
        std::fs::read(&validated.path).map_err(|error| crate::io_error(&validated.path, error))?;
    cancellation.check()?;

    let mut parser = Parser::new(&bytes).map_err(|error| DemoError::Parse(error.to_string()))?;
    let (verified_total_ticks, playback_time, tick_rate) =
        verified_replay_metadata(parser.replay_info())?;

    let observer = parser.add_observer(EventObserver {
        cancellation: cancellation.clone(),
        maximum_events: config.maximum_events,
        events: Vec::new(),
        identities: HashMap::new(),
        header_map_name: None,
        network_map_name: None,
        game_rules_rounds: GameRulesRoundCapture::default(),
        round_rosters: RoundRosterCapture::default(),
        entity_replay: EntityReplayCapture::new(config.entity_replay),
    });
    if let Err(error) = parser.run_to_end() {
        if cancellation.is_cancelled() {
            return Err(DemoError::Cancelled);
        }
        let message = error.to_string();
        if message.contains("event limit") {
            return Err(DemoError::EventLimitExceeded {
                limit: config.maximum_events,
            });
        }
        return Err(DemoError::Parse(message));
    }
    cancellation.check()?;
    let (
        events,
        observed_identities,
        header_map_name,
        network_map_name,
        game_rules_rounds,
        round_rosters,
        entity_frames,
        entity_unavailable,
    ) = {
        let mut observer = observer.borrow_mut();
        let entity_replay = std::mem::take(&mut observer.entity_replay);
        let (entity_frames, entity_unavailable) = entity_replay.into_parts();
        (
            observer.events.clone(),
            observer.identities.clone(),
            observer.header_map_name.clone(),
            observer.network_map_name.clone(),
            std::mem::take(&mut observer.game_rules_rounds).into_records(),
            std::mem::take(&mut observer.round_rosters).into_snapshots(),
            entity_frames,
            entity_unavailable,
        )
    };
    if events.is_empty() {
        return Err(DemoError::Parse("no game events were decoded".to_owned()));
    }

    let timeline_events = collect_timeline_events(&events, tick_rate, &observed_identities);
    let events = canonicalize_round_events(events, &game_rules_rounds, &round_rosters);
    let map_name = header_map_name
        .or(network_map_name)
        .or_else(|| find_map_name(&events))
        .ok_or(DemoError::MetadataUnavailable("map name"))?;
    let (mut rounds, players) = build_rounds_and_players(&events, tick_rate, &observed_identities)?;
    attach_entity_replay(&mut rounds, &entity_frames, entity_unavailable.as_deref());
    let teams = build_teams(&players, &rounds);
    let highlights = classify_highlights_with_players(&rounds, &players, config.highlights);
    Ok(MatchAnalysis {
        demo_id,
        map_name,
        tick_rate,
        duration_seconds: playback_time,
        verified_total_ticks: Some(verified_total_ticks),
        timeline_events,
        teams,
        players,
        rounds,
        highlights,
    })
}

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
