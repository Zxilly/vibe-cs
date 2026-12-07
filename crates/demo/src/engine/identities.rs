use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value};
use source2_demo::proto::CMsgPlayerInfo;

use super::{ParsedEvent, PlayerIdentities, PlayerIdentity};

pub(super) fn register_player_info(identities: &mut PlayerIdentities, info: &CMsgPlayerInfo) {
    let raw_user_id = info.userid;
    let user_id = raw_user_id
        .map(|value| value & 0xff)
        .filter(|value| *value > 0);
    let steam_id = info
        .steamid
        .filter(|value| *value > 0)
        .or_else(|| info.xuid.filter(|value| *value > 0));
    let Some(stable_id) = steam_id
        .map(|value| value.to_string())
        .or_else(|| user_id.map(|value| format!("userid:{value}")))
    else {
        return;
    };
    let name = info
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&stable_id)
        .to_owned();
    let previous = identities.get(&stable_id);
    let (spectator_slot, spectator_slot_conflicted) = match raw_user_id {
        None => previous.map_or((None, false), |identity| {
            (identity.spectator_slot, identity.spectator_slot_conflicted)
        }),
        Some(user_id) => match spectator_slot_from_userid(user_id) {
            None => (None, true),
            Some(slot) => match previous {
                Some(identity) if identity.spectator_slot_conflicted => (None, true),
                Some(identity)
                    if identity
                        .spectator_slot
                        .is_some_and(|existing| existing != slot) =>
                {
                    (None, true)
                }
                _ => (Some(slot), false),
            },
        },
    };
    let identity = PlayerIdentity {
        stable_id: stable_id.clone(),
        name,
        spectator_slot,
        spectator_slot_conflicted,
    };

    for existing in identities
        .values_mut()
        .filter(|existing| existing.stable_id == stable_id)
    {
        existing.clone_from(&identity);
    }
    identities.insert(stable_id.clone(), identity.clone());
    if let Some(user_id) = user_id {
        identities.insert(user_id.to_string(), identity.clone());
        identities.insert(format!("userid:{user_id}"), identity.clone());
    }
    if let Some(xuid) = info.xuid.filter(|value| *value > 0) {
        identities.insert(xuid.to_string(), identity.clone());
    }
    if let Some(steam_id) = info.steamid.filter(|value| *value > 0) {
        identities.insert(steam_id.to_string(), identity);
    }
}

pub(crate) fn spectator_slot_from_userid(user_id: i32) -> Option<u8> {
    let slot = (user_id & 0xff).checked_add(1)?;
    u8::try_from(slot)
        .ok()
        .filter(|slot| (1..=64).contains(slot))
}

pub(super) fn resolved_spectator_slots(identities: &PlayerIdentities) -> HashMap<String, u8> {
    let mut by_player = BTreeMap::<String, (bool, BTreeSet<u8>)>::new();
    for identity in identities.values() {
        let (conflicted, observed) = by_player.entry(identity.stable_id.clone()).or_default();
        *conflicted |= identity.spectator_slot_conflicted;
        if let Some(slot) = identity.spectator_slot {
            observed.insert(slot);
        }
    }
    let mut slot_counts = HashMap::<u8, usize>::new();
    for slot in by_player.values().filter_map(|(conflicted, observed)| {
        (!conflicted && observed.len() == 1)
            .then(|| observed.iter().next().copied())
            .flatten()
    }) {
        *slot_counts.entry(slot).or_default() += 1;
    }
    by_player
        .into_iter()
        .filter_map(|(player_id, (conflicted, observed))| {
            if conflicted || observed.len() != 1 {
                return None;
            }
            let slot = observed.into_iter().next()?;
            (slot_counts.get(&slot) == Some(&1)).then_some((player_id, slot))
        })
        .collect()
}

pub(super) fn collect_identities(
    events: &[ParsedEvent],
    observed_identities: &PlayerIdentities,
) -> PlayerIdentities {
    let mut identities = observed_identities.clone();
    for event in events.iter().filter(|event| {
        matches!(
            event.name.as_str(),
            "player_connect" | "player_connect_full" | "player_info" | "player_spawn"
        )
    }) {
        let user_id = field_string(&event.fields, &["userid", "user_id"])
            .as_deref()
            .and_then(normalize_raw_player_id);
        let stable_id = field_string(&event.fields, &["steamid", "xuid", "networkid"])
            .as_deref()
            .and_then(normalize_raw_player_id)
            .filter(|value| is_stable_player_id(value))
            .or_else(|| user_id.as_ref().map(|value| format!("userid:{value}")));
        let Some(stable_id) = stable_id else {
            continue;
        };
        let name = field_string(&event.fields, &["name", "player_name"])
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| stable_id.clone());
        let identity = PlayerIdentity {
            stable_id: stable_id.clone(),
            name,
            spectator_slot: None,
            spectator_slot_conflicted: false,
        };
        identities
            .entry(stable_id.clone())
            .or_insert_with(|| identity.clone());
        if let Some(user_id) = user_id {
            identities
                .entry(user_id.clone())
                .or_insert_with(|| identity.clone());
            identities
                .entry(format!("userid:{user_id}"))
                .or_insert_with(|| identity.clone());
        }
        for key in ["steamid", "xuid", "networkid"] {
            if let Some(alias) = field_string(&event.fields, &[key])
                .as_deref()
                .and_then(normalize_raw_player_id)
            {
                identities.entry(alias).or_insert_with(|| identity.clone());
            }
        }
    }
    identities
}

pub(super) fn team_side(value: i64) -> Option<&'static str> {
    match value {
        2 => Some("T"),
        3 => Some("CT"),
        _ => None,
    }
}

pub(super) fn normalize_team_side(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_uppercase().as_str() {
        "2" | "T" | "TERRORIST" | "TERRORISTS" => Some("T"),
        "3" | "CT" | "COUNTER-TERRORIST" | "COUNTER-TERRORISTS" | "COUNTERTERRORIST" => Some("CT"),
        _ => None,
    }
}

pub(super) fn canonical_player_id(
    raw_id: Option<&str>,
    identities: &PlayerIdentities,
) -> Option<String> {
    let raw_id = raw_id.and_then(normalize_raw_player_id)?;
    if let Some(identity) = identities.get(&raw_id) {
        return Some(identity.stable_id.clone());
    }
    if raw_id.starts_with("userid:") || is_stable_player_id(&raw_id) {
        Some(raw_id)
    } else {
        Some(format!("userid:{raw_id}"))
    }
}

fn normalize_raw_player_id(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || matches!(value, "0" | "-1" | "65535") {
        None
    } else {
        Some(value.to_owned())
    }
}

fn is_stable_player_id(value: &str) -> bool {
    (value.len() == 17 && value.bytes().all(|byte| byte.is_ascii_digit()))
        || value.starts_with("STEAM_")
        || value.starts_with("[U:")
}

fn field_value<'a>(fields: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| fields.get(*key))
}

pub(super) fn field_string(fields: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    match field_value(fields, keys)? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

pub(super) fn field_i64(fields: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    let value = field_value(fields, keys)?;
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
}

pub(super) fn field_f64(fields: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    field_value(fields, keys)?.as_f64()
}

pub(super) fn field_bool(fields: &Map<String, Value>, keys: &[&str]) -> bool {
    let Some(value) = field_value(fields, keys) else {
        return false;
    };
    value
        .as_bool()
        .unwrap_or_else(|| value.as_i64().is_some_and(|number| number != 0))
}
