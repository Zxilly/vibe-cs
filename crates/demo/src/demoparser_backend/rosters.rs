use std::collections::{BTreeMap, BTreeSet};

use ahash::AHashMap;
use demoparser::{
    first_pass::{
        parser_settings::{ParserInputs, rm_user_friendly_names},
        prop_controller::TICK_ID,
    },
    parse_demo::{Parser as FastParser, ParserResourceOptions, ParsingMode},
    second_pass::variants::{PropColumn, VarVec},
};
use vibe_cs_domain::{PlayerEquipmentSnapshot, ROUND_EQUIPMENT_DETAIL, RoundEquipmentSnapshot};

use super::{
    MAXIMUM_COMPETITIVE_ROUNDS, events::complete_competitive_roster, parser_decode_error,
    parser_resource_policy_error,
};
use crate::{
    DemoError, DemoResult,
    engine::{DemoEngineConfig, ParsedEvent},
};

pub(super) fn attach_selected_tick_rosters(
    events: &mut [ParsedEvent],
    bytes: &[u8],
    huffman: &Vec<(u8, u8)>,
    config: DemoEngineConfig,
) -> DemoResult<()> {
    let start_ticks = events
        .iter()
        .filter(|event| event.name == "round_start")
        .filter_map(|event| i32::try_from(event.tick).ok())
        .collect::<Vec<_>>();
    if start_ticks.is_empty() || start_ticks.len() > MAXIMUM_COMPETITIVE_ROUNDS {
        return Err(DemoError::ParserResourceLimit {
            resource: "round_roster_ticks".to_owned(),
            limit: MAXIMUM_COMPETITIVE_ROUNDS,
            actual: start_ticks.len(),
        });
    }

    let freeze_ends = round_freeze_ends(events);
    let wanted_ticks = start_ticks
        .into_iter()
        .chain(
            freeze_ends
                .values()
                .filter_map(|tick| i32::try_from(*tick).ok()),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let friendly_props = vec![
        "team_num".to_owned(),
        "current_equip_value".to_owned(),
        "balance".to_owned(),
    ];
    let real_props = rm_user_friendly_names(&friendly_props)
        .map_err(|error| DemoError::Parse(format!("demoparser roster properties: {error}")))?;
    let real_name_to_og_name = real_props
        .iter()
        .zip(&friendly_props)
        .map(|(real, friendly)| (real.clone(), friendly.clone()))
        .collect();
    let inputs = ParserInputs {
        real_name_to_og_name,
        wanted_players: Vec::new(),
        wanted_player_props: real_props,
        wanted_other_props: Vec::new(),
        wanted_prop_states: AHashMap::default(),
        wanted_ticks: wanted_ticks.clone(),
        wanted_events: Vec::new(),
        parse_ents: true,
        parse_projectiles: false,
        parse_grenades: false,
        parse_weapons: false,
        vector_props_as_lists: false,
        only_header: true,
        only_convars: false,
        huffman_lookup_table: huffman,
        order_by_steamid: true,
        list_props: false,
        fallback_bytes: None,
    };
    let mut parser = FastParser::with_resource_options(
        inputs,
        ParsingMode::Normal,
        ParserResourceOptions {
            max_game_events: config.maximum_events,
            max_collected_rows: MAXIMUM_COMPETITIVE_ROUNDS * 2 * 64,
            ..ParserResourceOptions::default()
        },
    )
    .map_err(parser_resource_policy_error)?;
    let output = parser.parse_demo(bytes).map_err(parser_decode_error)?;
    let team_prop_id = output
        .prop_controller
        .prop_infos
        .iter()
        .find(|info| info.prop_friendly_name == "team_num")
        .map(|info| info.id)
        .ok_or_else(|| DemoError::Parse("demoparser roster team property is absent".to_owned()))?;
    let equipment_prop_id = output
        .prop_controller
        .prop_infos
        .iter()
        .find(|prop| prop.prop_friendly_name == "current_equip_value")
        .map(|prop| prop.id);
    let money_prop_id = output
        .prop_controller
        .prop_infos
        .iter()
        .find(|prop| prop.prop_friendly_name == "balance")
        .map(|prop| prop.id);
    let states = selected_tick_player_states(
        &output.df_per_player,
        team_prop_id,
        equipment_prop_id,
        money_prop_id,
    );
    for event in events
        .iter_mut()
        .filter(|event| event.name == "round_start")
    {
        let roster = i32::try_from(event.tick)
            .ok()
            .and_then(|tick| states.get(&tick))
            .map(|players| {
                players
                    .iter()
                    .map(|(id, player)| (id.clone(), player.side.clone()))
                    .collect()
            })
            .and_then(complete_competitive_roster)
            .unwrap_or_default();
        event.fields.insert(
            "_round_roster".to_owned(),
            serde_json::to_value(roster).expect("round roster serialization cannot fail"),
        );
        if let Some(freeze_end_tick) = freeze_ends.get(&event.tick) {
            let players = i32::try_from(*freeze_end_tick)
                .ok()
                .and_then(|tick| states.get(&tick))
                .cloned()
                .unwrap_or_default();
            event.fields.insert(
                ROUND_EQUIPMENT_DETAIL.to_owned(),
                serde_json::to_value(RoundEquipmentSnapshot {
                    freeze_end_tick: *freeze_end_tick,
                    players,
                })
                .expect("equipment snapshot serialization cannot fail"),
            );
        }
    }
    Ok(())
}

pub(super) fn selected_tick_player_states(
    per_player: &AHashMap<u64, AHashMap<u32, PropColumn>>,
    team_prop_id: u32,
    equipment_prop_id: Option<u32>,
    money_prop_id: Option<u32>,
) -> BTreeMap<i32, BTreeMap<String, PlayerEquipmentSnapshot>> {
    let mut states = BTreeMap::<i32, BTreeMap<String, PlayerEquipmentSnapshot>>::new();
    for (steam_id, columns) in per_player {
        if *steam_id == 0 {
            continue;
        }
        let Some(VarVec::I32(ticks)) = columns
            .get(&TICK_ID)
            .and_then(|column| column.data.as_ref())
        else {
            continue;
        };
        let Some(teams) = columns
            .get(&team_prop_id)
            .and_then(|column| column.data.as_ref())
        else {
            continue;
        };
        for (index, tick) in ticks.iter().enumerate() {
            let Some(tick) = tick else {
                continue;
            };
            let team = match team_number_at(teams, index) {
                Some(2) => "T",
                Some(3) => "CT",
                _ => continue,
            };
            let equipment_value = equipment_prop_id
                .and_then(|id| columns.get(&id))
                .and_then(|column| column.data.as_ref())
                .and_then(|values| team_number_at(values, index))
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value <= 100_000);
            let money = money_prop_id
                .and_then(|id| columns.get(&id))
                .and_then(|column| column.data.as_ref())
                .and_then(|values| team_number_at(values, index))
                .and_then(|value| u32::try_from(value).ok());
            states.entry(*tick).or_default().insert(
                steam_id.to_string(),
                PlayerEquipmentSnapshot {
                    side: team.to_owned(),
                    equipment_value,
                    money,
                },
            );
        }
    }
    states
}

pub(super) fn round_freeze_ends(events: &[ParsedEvent]) -> BTreeMap<u64, u64> {
    let mut result = BTreeMap::new();
    let mut start = None;
    let mut freeze_ticks = BTreeSet::new();
    for event in events {
        match event.name.as_str() {
            "round_start" => {
                start = Some(event.tick);
                freeze_ticks.clear();
            }
            "round_freeze_end" if start.is_some() => {
                freeze_ticks.insert(event.tick);
            }
            "round_end" => {
                if let (Some(start), Some(freeze)) = (start.take(), freeze_ticks.first().copied())
                    && freeze_ticks.len() == 1
                    && freeze >= start
                    && freeze <= event.tick
                {
                    result.insert(start, freeze);
                }
                freeze_ticks.clear();
            }
            _ => {}
        }
    }
    result
}

fn team_number_at(values: &VarVec, index: usize) -> Option<i64> {
    match values {
        VarVec::I32(values) => values.get(index).copied().flatten().map(i64::from),
        VarVec::U32(values) => values.get(index).copied().flatten().map(i64::from),
        _ => None,
    }
}
