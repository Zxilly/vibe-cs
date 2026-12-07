use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};
use source2_demo::prelude::*;
use source2_demo::proto::{
    CDemoFileHeader, CMsgPlayerInfo, CNetMsgSignonState, CSvcMsgClearAllStringTables,
};

use super::{
    ParsedEvent, PlayerIdentities,
    identities::{field_string, register_player_info, team_side},
};
use crate::{ParseCancellation, entity_replay::EntityReplayCapture};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GameRulesRoundSnapshot {
    pub(super) total_rounds_played: u32,
    pub(super) round_start_number: u32,
    pub(super) winner_team: i64,
    pub(super) end_reason: i64,
    pub(super) end_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GameRulesRoundRecord {
    pub(super) number: u32,
    pub(super) start_tick: u64,
    pub(super) end_tick: u64,
    pub(super) winner_team: i64,
    pub(super) end_reason: i64,
    pub(super) end_message: String,
}

#[derive(Debug, Default)]
pub(super) struct GameRulesRoundCapture {
    last_total_rounds: Option<u32>,
    starts: BTreeMap<u32, u64>,
    records: Vec<GameRulesRoundRecord>,
}

#[derive(Debug, Default)]
pub(super) struct RoundRosterCapture {
    current: BTreeMap<String, String>,
    snapshots: Vec<(u64, BTreeMap<String, String>)>,
}

impl RoundRosterCapture {
    fn observe(&mut self, tick: u64, player_id: String, team: String) {
        if self.current.get(&player_id) == Some(&team) {
            return;
        }
        self.current.insert(player_id, team);
        self.snapshots.push((tick, self.current.clone()));
    }

    pub(super) fn into_snapshots(self) -> Vec<(u64, BTreeMap<String, String>)> {
        self.snapshots
    }
}

impl GameRulesRoundCapture {
    pub(super) fn observe(&mut self, tick: u64, snapshot: GameRulesRoundSnapshot) {
        let active_round = snapshot.round_start_number.saturating_add(1);
        self.starts.entry(active_round).or_insert(tick);

        let Some(previous_total) = self.last_total_rounds.replace(snapshot.total_rounds_played)
        else {
            return;
        };
        if snapshot.total_rounds_played <= previous_total {
            return;
        }
        let number = snapshot.total_rounds_played;
        let Some(start_tick) = self.starts.get(&number).copied() else {
            return;
        };
        self.records.push(GameRulesRoundRecord {
            number,
            start_tick,
            end_tick: tick,
            winner_team: snapshot.winner_team,
            end_reason: snapshot.end_reason,
            end_message: snapshot.end_message,
        });
    }

    pub(super) fn into_records(self) -> Vec<GameRulesRoundRecord> {
        self.records
    }
}

#[derive(Debug)]
pub(super) struct EventObserver {
    pub(super) cancellation: ParseCancellation,
    pub(super) maximum_events: usize,
    pub(super) events: Vec<ParsedEvent>,
    pub(super) identities: PlayerIdentities,
    pub(super) header_map_name: Option<String>,
    pub(super) network_map_name: Option<String>,
    pub(super) game_rules_rounds: GameRulesRoundCapture,
    pub(super) round_rosters: RoundRosterCapture,
    pub(super) entity_replay: EntityReplayCapture,
}

impl Observer for EventObserver {
    fn interests(&self) -> Interests {
        Interests::BASE_GAME_EVENT
            | Interests::DEMO_MESSAGE
            | Interests::NET_MESSAGE
            | Interests::SVC_MESSAGE
            | Interests::TICK_START
            | Interests::TICK_END
            | Interests::ENTITY_STATE
            | Interests::ENTITY_EVENTS
            | Interests::STRING_TABLE_STATE
            | Interests::STRING_TABLE_ENTRIES
    }

    fn on_demo_command(
        &mut self,
        _context: &Context,
        message_type: EDemoCommands,
        message: &[u8],
    ) -> ObserverResult {
        if self.header_map_name.is_none() {
            self.header_map_name = map_name_from_demo_message(message_type, message);
        }
        Ok(())
    }

    fn on_net_message(
        &mut self,
        _context: &Context,
        message_type: NetMessages,
        message: &[u8],
    ) -> ObserverResult {
        if self.network_map_name.is_none() {
            self.network_map_name = map_name_from_net_message(message_type, message);
        }
        Ok(())
    }

    fn on_svc_message(
        &mut self,
        _context: &Context,
        message_type: SvcMessages,
        message: &[u8],
    ) -> ObserverResult {
        if self.network_map_name.is_none() {
            self.network_map_name = map_name_from_svc_message(message_type, message);
        }
        Ok(())
    }

    fn on_tick_start(&mut self, _context: &Context) -> ObserverResult {
        if self.cancellation.is_cancelled() {
            return Err(std::io::Error::other("demo parsing cancelled").into());
        }
        Ok(())
    }

    fn on_game_event(&mut self, context: &Context, event: &GameEvent) -> ObserverResult {
        if self.cancellation.is_cancelled() {
            return Err(std::io::Error::other("demo parsing cancelled").into());
        }
        if self.events.len() >= self.maximum_events {
            return Err(std::io::Error::other("demo event limit exceeded").into());
        }
        let fields = event
            .iter()
            .map(|(key, value)| (key.to_owned(), event_value_to_json(value)))
            .collect();
        self.events.push(ParsedEvent {
            sequence: u64::try_from(self.events.len()).unwrap_or(u64::MAX),
            tick: u64::from(context.tick()),
            name: event.name().to_owned(),
            fields,
        });
        Ok(())
    }

    fn on_tick_end(&mut self, context: &Context) -> ObserverResult {
        if self.cancellation.is_cancelled() {
            return Err(std::io::Error::other("demo parsing cancelled").into());
        }
        self.entity_replay.capture_tick(context);
        Ok(())
    }

    fn on_entity(
        &mut self,
        context: &Context,
        _event: EntityEvents,
        entity: &Entity,
    ) -> ObserverResult {
        if let Some(snapshot) = game_rules_round_snapshot(entity) {
            self.game_rules_rounds
                .observe(u64::from(context.tick()), snapshot);
        }
        if let Some((player_id, team)) = controller_player_team(entity) {
            self.round_rosters
                .observe(u64::from(context.tick()), player_id, team);
        }
        Ok(())
    }

    fn on_string_table(
        &mut self,
        _context: &Context,
        table: &StringTable,
        modified: &[i32],
    ) -> ObserverResult {
        if table.name() != "userinfo" {
            return Ok(());
        }
        for index in modified {
            let Ok(index) = usize::try_from(*index) else {
                continue;
            };
            let Ok(row) = table.get_row(index) else {
                continue;
            };
            let Some(data) = row.value() else {
                continue;
            };
            let Ok(info) = CMsgPlayerInfo::decode(data) else {
                continue;
            };
            register_player_info(&mut self.identities, &info);
        }
        Ok(())
    }
}

fn event_value_to_json(value: &EventValue) -> Value {
    match value {
        EventValue::String(value) => Value::String(value.clone()),
        EventValue::Float(value) => {
            serde_json::Number::from_f64(f64::from(*value)).map_or(Value::Null, Value::Number)
        }
        EventValue::Int(value) => Value::from(*value),
        EventValue::Bool(value) => Value::from(*value),
        EventValue::Byte(value) => Value::from(*value),
        EventValue::U64(value) => Value::from(*value),
    }
}

fn game_rules_round_snapshot(entity: &Entity) -> Option<GameRulesRoundSnapshot> {
    if entity.class().name() != "CCSGameRulesProxy" {
        return None;
    }
    let fields = entity.fields();
    Some(GameRulesRoundSnapshot {
        total_rounds_played: u32::try_from(game_rules_integer(
            &fields,
            "m_pGameRules.m_totalRoundsPlayed",
        )?)
        .ok()?,
        round_start_number: u32::try_from(game_rules_integer(
            &fields,
            "m_pGameRules.m_iRoundStartRoundNumber",
        )?)
        .ok()?,
        winner_team: game_rules_integer(&fields, "m_pGameRules.m_iRoundEndWinnerTeam")?,
        end_reason: game_rules_integer(&fields, "m_pGameRules.m_eRoundEndReason")?,
        end_message: game_rules_string(&fields, "m_pGameRules.m_sRoundEndMessage")?.to_owned(),
    })
}

fn controller_player_team(entity: &Entity) -> Option<(String, String)> {
    if entity.class().name() != "CCSPlayerController" {
        return None;
    }
    let fields = entity.fields();
    let steam_id = entity_unsigned(&fields, "m_steamID").filter(|value| *value > 0)?;
    let team = entity_unsigned(&fields, "m_iTeamNum")
        .and_then(|value| i64::try_from(value).ok())
        .and_then(team_side)?;
    Some((steam_id.to_string(), team.to_owned()))
}

fn entity_unsigned(fields: &[EntityField<'_>], name: &str) -> Option<u64> {
    let value = fields
        .iter()
        .find(|field| field.name == name || field.name.ends_with(&format!(".{name}")))?
        .value?;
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

fn game_rules_integer(fields: &[EntityField<'_>], name: &str) -> Option<i64> {
    let value = fields.iter().find(|field| field.name == name)?.value?;
    match value {
        FieldValue::Signed8(value) => Some(i64::from(*value)),
        FieldValue::Signed16(value) => Some(i64::from(*value)),
        FieldValue::Signed32(value) => Some(i64::from(*value)),
        FieldValue::Signed64(value) => Some(*value),
        FieldValue::Unsigned8(value) => Some(i64::from(*value)),
        FieldValue::Unsigned16(value) => Some(i64::from(*value)),
        FieldValue::Unsigned32(value) => Some(i64::from(*value)),
        FieldValue::Unsigned64(value) => i64::try_from(*value).ok(),
        _ => None,
    }
}

fn game_rules_string<'a>(fields: &'a [EntityField<'a>], name: &str) -> Option<&'a str> {
    let value = fields.iter().find(|field| field.name == name)?.value?;
    match value {
        FieldValue::String(value) => Some(value),
        _ => None,
    }
}

pub(super) fn canonicalize_round_events(
    mut events: Vec<ParsedEvent>,
    records: &[GameRulesRoundRecord],
    roster_snapshots: &[(u64, BTreeMap<String, String>)],
) -> Vec<ParsedEvent> {
    if records.is_empty() {
        return events;
    }
    events.retain(|event| !matches!(event.name.as_str(), "round_start" | "round_end"));
    let mut sequence = events
        .iter()
        .map(|event| event.sequence)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    for record in records {
        let mut start_fields = Map::new();
        start_fields.insert("round_number".to_owned(), Value::from(record.number));
        start_fields.insert(
            "source".to_owned(),
            Value::String("CCSGameRulesProxy".to_owned()),
        );
        if let Some(roster) = roster_for_round(record, roster_snapshots) {
            start_fields.insert(
                "_round_roster".to_owned(),
                serde_json::to_value(roster).expect("round roster serialization cannot fail"),
            );
        }
        events.push(ParsedEvent {
            sequence,
            tick: record.start_tick,
            name: "round_start".to_owned(),
            fields: start_fields,
        });
        sequence = sequence.saturating_add(1);

        let mut end_fields = Map::new();
        end_fields.insert("round_number".to_owned(), Value::from(record.number));
        end_fields.insert("winner".to_owned(), Value::from(record.winner_team));
        end_fields.insert("reason_code".to_owned(), Value::from(record.end_reason));
        end_fields.insert(
            "reason".to_owned(),
            Value::String(record.end_message.clone()),
        );
        end_fields.insert(
            "source".to_owned(),
            Value::String("CCSGameRulesProxy".to_owned()),
        );
        events.push(ParsedEvent {
            sequence,
            tick: record.end_tick,
            name: "round_end".to_owned(),
            fields: end_fields,
        });
        sequence = sequence.saturating_add(1);
    }
    events.sort_by_key(|event| {
        let boundary_order = match event.name.as_str() {
            "round_start" => 0_u8,
            "round_end" => 2,
            _ => 1,
        };
        (event.tick, boundary_order, event.sequence)
    });
    events
}

fn roster_for_round<'a>(
    record: &GameRulesRoundRecord,
    snapshots: &'a [(u64, BTreeMap<String, String>)],
) -> Option<&'a BTreeMap<String, String>> {
    snapshots
        .iter()
        .rfind(|(tick, roster)| {
            *tick <= record.end_tick
                && roster.len() >= 4
                && roster.values().collect::<BTreeSet<_>>().len() == 2
        })
        .map(|(_, roster)| roster)
}

pub(super) fn find_map_name(events: &[ParsedEvent]) -> Option<String> {
    events
        .iter()
        .filter(|event| {
            matches!(
                event.name.as_str(),
                "server_spawn" | "game_newmap" | "begin_new_match"
            )
        })
        .find_map(|event| field_string(&event.fields, &["mapname", "map_name", "map"]))
        .filter(|name| !name.trim().is_empty())
}

pub(super) fn map_name_from_demo_message(
    message_type: EDemoCommands,
    message: &[u8],
) -> Option<String> {
    if message_type != EDemoCommands::DemFileHeader {
        return None;
    }
    let message = CDemoFileHeader::decode(message).ok()?;
    nonempty_map_name(message.map_name)
}

pub(super) fn map_name_from_net_message(
    message_type: NetMessages,
    message: &[u8],
) -> Option<String> {
    if message_type != NetMessages::NetSignonState {
        return None;
    }
    let message = CNetMsgSignonState::decode(message).ok()?;
    nonempty_map_name(message.map_name)
}

pub(super) fn map_name_from_svc_message(
    message_type: SvcMessages,
    message: &[u8],
) -> Option<String> {
    if message_type != SvcMessages::SvcClearAllStringTables {
        return None;
    }
    let message = CSvcMsgClearAllStringTables::decode(message).ok()?;
    nonempty_map_name(message.mapname)
}

fn nonempty_map_name(map_name: Option<String>) -> Option<String> {
    let map_name = map_name?.trim().to_owned();
    (!map_name.is_empty()).then_some(map_name)
}
