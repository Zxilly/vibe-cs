use std::collections::{BTreeMap, HashMap};

use demoparser::second_pass::{
    game_events::GameEvent, parser_settings::PlayerEndMetaData, variants::Variant,
};
use serde_json::{Map, Value};

use super::MAXIMUM_COMPETITIVE_ROUNDS;
use crate::{
    DemoError, DemoResult,
    engine::{ParsedEvent, PlayerIdentities, PlayerIdentity},
};

pub(super) fn event_is_warmup(event: &ParsedEvent) -> bool {
    event
        .fields
        .get("is_warmup_period")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(super) fn competitive_events(mut events: Vec<ParsedEvent>) -> DemoResult<Vec<ParsedEvent>> {
    let mut starts = HashMap::<u64, ParsedEvent>::new();
    let mut ends = HashMap::<u64, ParsedEvent>::new();
    for event in &events {
        let round = event
            .fields
            .get("total_rounds_played")
            .and_then(Value::as_u64);
        match (event.name.as_str(), round) {
            ("round_start", Some(completed)) => {
                starts
                    .entry(completed.saturating_add(1))
                    .or_insert_with(|| event.clone());
            }
            ("round_end", Some(number)) if number > 0 && has_round_winner(&event.fields) => {
                ends.entry(number).or_insert_with(|| event.clone());
            }
            _ => {}
        }
    }
    let mut boundaries = starts
        .into_iter()
        .filter_map(|(number, start)| {
            let end = ends.remove(&number)?;
            (start.tick <= end.tick).then_some((number, start, end))
        })
        .collect::<Vec<_>>();
    boundaries.sort_by_key(|(number, _, _)| *number);
    if boundaries.is_empty() {
        let round_samples = events
            .iter()
            .filter(|event| matches!(event.name.as_str(), "round_start" | "round_end"))
            .take(3)
            .map(|event| format!("{}@{} {:?}", event.name, event.tick, event.fields))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(DemoError::Parse(format!(
            "demoparser decoded no paired competitive round boundaries: {round_samples}"
        )));
    }
    if boundaries.len() > MAXIMUM_COMPETITIVE_ROUNDS {
        return Err(DemoError::ParserResourceLimit {
            resource: "competitive_rounds".to_owned(),
            limit: MAXIMUM_COMPETITIVE_ROUNDS,
            actual: boundaries.len(),
        });
    }

    events.sort_by_key(|event| (event.tick, event.sequence));
    let mut selected = Vec::new();
    let mut cursor = 0;
    for (_, mut start, end) in boundaries {
        let start_key = (start.tick, start.sequence);
        let end_key = (end.tick, end.sequence);
        while cursor < events.len() && (events[cursor].tick, events[cursor].sequence) < start_key {
            cursor += 1;
        }
        let mut interval_events = Vec::new();
        while cursor < events.len() && (events[cursor].tick, events[cursor].sequence) < end_key {
            if !matches!(events[cursor].name.as_str(), "round_start" | "round_end") {
                interval_events.push(events[cursor].clone());
            }
            cursor += 1;
        }
        let roster = round_roster(&interval_events);
        let roster = complete_competitive_roster(roster);
        start.fields.insert(
            "_round_roster".to_owned(),
            serde_json::to_value(roster.unwrap_or_default())
                .expect("round roster serialization cannot fail"),
        );
        selected.push(start);
        selected.extend(interval_events);
        selected.push(end);
    }
    selected.sort_by_key(|event| (event.tick, event.sequence));
    Ok(selected)
}

pub(super) fn complete_competitive_roster(
    roster: BTreeMap<String, String>,
) -> Option<BTreeMap<String, String>> {
    let terrorists = roster.values().filter(|team| team.as_str() == "T").count();
    let counter_terrorists = roster.values().filter(|team| team.as_str() == "CT").count();
    (roster.len() == 10 && terrorists == 5 && counter_terrorists == 5).then_some(roster)
}

fn has_round_winner(fields: &Map<String, Value>) -> bool {
    match fields.get("winner") {
        Some(Value::Number(number)) => number.as_i64().is_some(),
        Some(Value::String(side)) => {
            matches!(side.trim().to_ascii_uppercase().as_str(), "T" | "CT")
        }
        _ => false,
    }
}

fn round_roster(events: &[ParsedEvent]) -> BTreeMap<String, String> {
    let mut roster = BTreeMap::new();
    for event in events {
        for role in ["user", "attacker", "assister"] {
            let Some(steam_id) = event
                .fields
                .get(&format!("{role}_steamid"))
                .and_then(json_u64)
                .filter(|steam_id| *steam_id > 0)
            else {
                continue;
            };
            let Some(team) = event
                .fields
                .get(&format!("{role}_team_num"))
                .and_then(Value::as_i64)
                .and_then(|team| match team {
                    2 => Some("T"),
                    3 => Some("CT"),
                    _ => None,
                })
            else {
                continue;
            };
            roster.insert(steam_id.to_string(), team.to_owned());
        }
    }
    roster
}

fn json_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

pub(crate) fn collect_player_identities(
    player_md: &[PlayerEndMetaData],
    roster: &[PlayerEndMetaData],
    events: &[GameEvent],
    player_userids: &BTreeMap<u64, Option<i32>>,
) -> PlayerIdentities {
    let mut identities = PlayerIdentities::new();
    for player in player_md.iter().chain(roster) {
        if let Some(steam_id) = player.steamid.filter(|id| *id > 0) {
            register_identity(&mut identities, steam_id, player.name.as_deref());
        }
    }
    for event in events {
        let values = event
            .fields
            .iter()
            .filter_map(|field| field.data.as_ref().map(|data| (field.name.as_str(), data)))
            .collect::<HashMap<_, _>>();
        for role in ["user", "attacker", "assister"] {
            let Some(Variant::U64(steam_id)) = values.get(format!("{role}_steamid").as_str())
            else {
                continue;
            };
            let name = match values.get(format!("{role}_name").as_str()) {
                Some(Variant::String(name)) => Some(name.as_str()),
                _ => None,
            };
            register_identity(&mut identities, *steam_id, name);
        }
    }
    for (&steam_id, &user_id) in player_userids {
        let Some(identity) = identities.get_mut(&steam_id.to_string()) else {
            continue;
        };
        if let Some(slot) = user_id.and_then(crate::engine::spectator_slot_from_userid) {
            identity.spectator_slot = Some(slot);
        } else {
            identity.spectator_slot = None;
            identity.spectator_slot_conflicted = true;
        }
    }
    identities
}

fn register_identity(identities: &mut PlayerIdentities, steam_id: u64, name: Option<&str>) {
    let stable_id = steam_id.to_string();
    let name = name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&stable_id)
        .to_owned();
    identities.insert(
        stable_id.clone(),
        PlayerIdentity {
            stable_id,
            name,
            spectator_slot: None,
            spectator_slot_conflicted: false,
        },
    );
}

pub(crate) fn convert_event(sequence: u64, event: GameEvent) -> ParsedEvent {
    let mut fields: Map<String, Value> = event
        .fields
        .into_iter()
        .filter_map(|field| field.data.map(|data| (field.name, variant_to_json(data))))
        .collect();
    add_alias(&mut fields, "attacker_team_num", "attackerteam");
    add_alias(&mut fields, "user_team_num", "userteam");
    if fields.get("winner").is_some_and(Value::is_string) {
        add_alias(&mut fields, "winner", "winner_name");
    }
    if event.name == "round_end"
        && let Some(reason) = fields.get("reason").and_then(Value::as_str)
        && let Some(message) = canonical_round_reason(reason)
    {
        fields.insert("reason".to_owned(), Value::String(message.to_owned()));
    }
    // Generic event coordinates belong to the event subject (`user`). Attacker coordinates stay
    // role-qualified so downstream consumers cannot accidentally draw a victim at the shooter's
    // position. Native effect coordinates already use `x/y/z` and therefore remain untouched.
    for (source, target) in [("user_X", "x"), ("user_Y", "y"), ("user_Z", "z")] {
        add_alias(&mut fields, source, target);
    }
    ParsedEvent {
        sequence,
        tick: u64::try_from(event.tick).unwrap_or_default(),
        name: event.name,
        fields,
    }
}

pub(super) fn canonical_round_reason(reason: &str) -> Option<&'static str> {
    match reason {
        "t_killed" => Some("#SFUI_Notice_CTs_Win"),
        "ct_killed" => Some("#SFUI_Notice_Terrorists_Win"),
        "bomb_defused" => Some("#SFUI_Notice_Bomb_Defused"),
        "bomb_exploded" => Some("#SFUI_Notice_Target_Bombed"),
        "time_ran_out" => Some("#SFUI_Notice_Target_Saved"),
        _ => None,
    }
}

fn add_alias(fields: &mut Map<String, Value>, source: &str, target: &str) {
    if !fields.contains_key(target)
        && let Some(value) = fields.get(source).cloned()
    {
        fields.insert(target.to_owned(), value);
    }
}

fn variant_to_json(value: Variant) -> Value {
    match value {
        Variant::Bool(value) => Value::Bool(value),
        Variant::U32(value) => Value::from(value),
        Variant::I32(value) => Value::from(value),
        Variant::F32(value) => {
            serde_json::Number::from_f64(f64::from(value)).map_or(Value::Null, Value::Number)
        }
        Variant::U64(value) => Value::from(value),
        Variant::String(value) => Value::String(value),
        Variant::VecXY(value) => Value::Array(value.into_iter().map(Value::from).collect()),
        Variant::VecXYZ(value) => Value::Array(value.into_iter().map(Value::from).collect()),
        Variant::StringVec(value) => Value::Array(value.into_iter().map(Value::from).collect()),
        Variant::U32Vec(value) => Value::Array(value.into_iter().map(Value::from).collect()),
        Variant::U64Vec(value) => Value::Array(value.into_iter().map(Value::from).collect()),
        Variant::Stickers(value) => serde_json::to_value(value).unwrap_or(Value::Null),
        Variant::InputHistory(value) => serde_json::to_value(value).unwrap_or(Value::Null),
        Variant::UserCmdSubtickMoves(value) => serde_json::to_value(value).unwrap_or(Value::Null),
        Variant::List(value) => Value::Array(value.into_iter().map(variant_to_json).collect()),
        Variant::Bytes(value) => Value::Array(value.into_iter().map(Value::from).collect()),
    }
}
