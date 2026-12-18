use std::path::Path;

use ahash::AHashMap;
use demoparser::{
    first_pass::{
        parser_settings::{ParserInputs, rm_user_friendly_names},
        read_bits::DemoParserError,
    },
    parse_demo::{Parser as FastParser, ParserResourceError, ParserResourceOptions, ParsingMode},
    second_pass::parser_settings::create_huffman_lookup_table,
};
use sha2::{Digest, Sha256};
use source2_demo::prelude::Parser as MetadataParser;
use uuid::Uuid;
use vibe_cs_domain::MatchAnalysis;

use crate::{
    DemoError, DemoResult, ParseCancellation,
    engine::{
        DemoEngineConfig, build_rounds_and_players, build_teams, collect_timeline_events,
        verified_replay_metadata,
    },
    entity_replay::attach_entity_replay,
    validate_demo,
};

mod events;
mod rosters;
#[cfg(test)]
mod tests;

pub(crate) use self::events::{collect_player_identities, convert_event};
use self::{
    events::{competitive_events, event_is_warmup},
    rosters::attach_selected_tick_rosters,
};

const FAST_EVENTS: &[&str] = &[
    "round_start",
    "round_freeze_end",
    "round_end",
    "player_death",
    "weapon_fire",
    "player_hurt",
    "bomb_planted",
    "bomb_defused",
    "bomb_exploded",
    "item_purchase",
    "grenade_thrown",
    "hegrenade_detonate",
    "flashbang_detonate",
    "smokegrenade_detonate",
    "smokegrenade_expired",
    "decoy_started",
    "decoy_detonate",
    "inferno_startburn",
    "inferno_expire",
    "player_blind",
];
const MAXIMUM_COMPETITIVE_ROUNDS: usize = 128;

pub(crate) fn analyze_fast(
    path: &Path,
    demo_id: Uuid,
    config: DemoEngineConfig,
    cancellation: &ParseCancellation,
) -> DemoResult<MatchAnalysis> {
    let validated = validate_demo(path, config.validation, cancellation)?;
    cancellation.check()?;
    // The worker owns these immutable bytes for the full parse. This avoids mapping a file that
    // another process could truncate while demoparser's parallel workers still hold slices.
    let bytes =
        std::fs::read(&validated.path).map_err(|error| crate::io_error(&validated.path, error))?;
    let actual_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let actual_sha256 = hex::encode(Sha256::digest(&bytes));
    if actual_size != validated.size || actual_sha256 != validated.sha256 {
        return Err(DemoError::Io {
            path: validated.path,
            source: std::io::Error::other("demo changed while it was being opened for parsing"),
        });
    }
    cancellation.check()?;

    let metadata = MetadataParser::new(&bytes)
        .map_err(|error| DemoError::Parse(format!("metadata parser: {error}")))?;
    let (verified_total_ticks, playback_time, tick_rate) =
        verified_replay_metadata(metadata.replay_info())?;

    let huffman = create_huffman_lookup_table();
    let wanted_player_props = ["X", "Y", "Z", "team_num"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let wanted_other_props = ["total_rounds_played", "is_warmup_period"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let real_player_props = rm_user_friendly_names(&wanted_player_props)
        .map_err(|error| DemoError::Parse(format!("demoparser player properties: {error}")))?;
    let real_other_props = rm_user_friendly_names(&wanted_other_props)
        .map_err(|error| DemoError::Parse(format!("demoparser match properties: {error}")))?;
    let real_name_to_og_name = real_player_props
        .iter()
        .zip(&wanted_player_props)
        .chain(real_other_props.iter().zip(&wanted_other_props))
        .map(|(real, friendly)| (real.clone(), friendly.clone()))
        .collect::<AHashMap<_, _>>();
    let inputs = ParserInputs {
        real_name_to_og_name,
        wanted_players: Vec::new(),
        wanted_player_props: real_player_props,
        wanted_other_props: real_other_props,
        wanted_prop_states: AHashMap::default(),
        wanted_ticks: Vec::new(),
        wanted_events: FAST_EVENTS.iter().map(ToString::to_string).collect(),
        parse_ents: true,
        parse_projectiles: false,
        parse_grenades: false,
        parse_weapons: false,
        vector_props_as_lists: false,
        only_header: true,
        only_convars: false,
        huffman_lookup_table: &huffman,
        order_by_steamid: false,
        list_props: false,
        fallback_bytes: None,
    };
    let mut parser = FastParser::with_resource_options(
        inputs,
        ParsingMode::Normal,
        ParserResourceOptions {
            max_game_events: config.maximum_events,
            max_collected_rows: 0,
            ..ParserResourceOptions::default()
        },
    )
    .map_err(parser_resource_policy_error)?;
    let output = parser.parse_demo(&bytes).map_err(parser_decode_error)?;
    cancellation.check()?;

    if output.game_events.len() > config.maximum_events {
        return Err(DemoError::EventLimitExceeded {
            limit: config.maximum_events,
        });
    }

    let map_name = output
        .header
        .as_ref()
        .and_then(|header| header.get("map_name"))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .ok_or(DemoError::MetadataUnavailable("map name"))?;
    let identities = collect_player_identities(
        &output.player_md,
        &output.roster,
        &output.game_events,
        &output.player_userids,
    );
    let mut events = output
        .game_events
        .into_iter()
        .enumerate()
        .map(|(sequence, event)| convert_event(sequence as u64, event))
        .filter(|event| !event_is_warmup(event))
        .collect::<Vec<_>>();
    let timeline_events = collect_timeline_events(&events, tick_rate, &identities);
    events = competitive_events(events)?;
    attach_selected_tick_rosters(&mut events, &bytes, &huffman, config)?;
    if events.len() > config.maximum_events {
        return Err(DemoError::EventLimitExceeded {
            limit: config.maximum_events,
        });
    }
    let (mut rounds, players) = build_rounds_and_players(&events, tick_rate, &identities)?;
    attach_entity_replay(
        &mut rounds,
        &[],
        Some(
            "fast statistics parsing omits dense entity replay; request replay as a separate operation",
        ),
    );
    let teams = build_teams(&players, &rounds);
    let highlights = crate::classify_highlights_with_players(&rounds, &players, config.highlights);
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

pub(crate) fn parser_resource_policy_error(error: ParserResourceError) -> DemoError {
    let (resource, limit, actual) = match error {
        ParserResourceError::InvalidThreadCount { requested, maximum } => {
            ("rayon_threads", maximum, requested)
        }
        ParserResourceError::InvalidResourceLimit {
            resource,
            requested,
            maximum,
        } => (resource, maximum, requested),
        ParserResourceError::InvalidHuffmanTableLength { expected, actual } => {
            ("huffman_lookup_table", expected, actual)
        }
        ParserResourceError::ThreadPoolBuild(message) => {
            return DemoError::Parse(format!("demoparser thread pool: {message}"));
        }
    };
    DemoError::ParserResourceLimit {
        resource: resource.to_owned(),
        limit,
        actual,
    }
}

pub(crate) fn parser_decode_error(error: DemoParserError) -> DemoError {
    match error {
        DemoParserError::ResourceLimitExceeded {
            resource,
            limit,
            actual,
        } => DemoError::ParserResourceLimit {
            resource: resource.to_owned(),
            limit,
            actual,
        },
        error => DemoError::Parse(format!("demoparser: {error}")),
    }
}
