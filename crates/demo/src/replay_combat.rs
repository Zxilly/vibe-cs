//! Packet-tick combat and throw evidence, shared by both replay producers.
use std::collections::HashMap;

use demoparser::{
    maps::HIT_GROUP,
    second_pass::{game_events::GameEvent, variants::Variant},
};
use vibe_cs_domain::{
    ReplayDeathEvent, ReplayGrenadeKind, ReplayGrenadeThrowEvent, ReplayHurtEvent,
};

use crate::replay_weapon_fire::firearm;

pub(crate) fn event_field<'a>(event: &'a GameEvent, name: &str) -> Option<&'a Variant> {
    event
        .fields
        .iter()
        .find(|field| field.name == name)?
        .data
        .as_ref()
}

pub(crate) fn event_unsigned(event: &GameEvent, name: &str) -> Option<u32> {
    match event_field(event, name)? {
        Variant::U32(n) => Some(*n),
        Variant::I32(n) => u32::try_from(*n).ok(),
        _ => None,
    }
}

pub(crate) fn event_bool(event: &GameEvent, name: &str) -> Option<bool> {
    match event_field(event, name)? {
        Variant::Bool(value) => Some(*value),
        _ => None,
    }
}

fn event_text<'a>(event: &'a GameEvent, name: &str) -> Option<&'a str> {
    match event_field(event, name)? {
        Variant::String(value) => Some(value),
        _ => None,
    }
}

fn hitgroup(event: &GameEvent) -> Option<u8> {
    let group = event_unsigned(event, "hitgroup").or_else(|| {
        let name = event_text(event, "hitgroup")?;
        name.parse().ok().or_else(|| {
            HIT_GROUP.entries().find_map(|(&number, &label)| {
                (label == name)
                    .then(|| u32::try_from(number).ok())
                    .flatten()
            })
        })
    })?;
    u8::try_from(group).ok().filter(|&group| group != u8::MAX)
}

fn grenade(name: &str) -> Option<(ReplayGrenadeKind, u16)> {
    use ReplayGrenadeKind::{Decoy, Flash, He, Incendiary, Molotov, Smoke};
    Some(match name.strip_prefix("weapon_").unwrap_or(name) {
        "flashbang" => (Flash, 43),
        "hegrenade" => (He, 44),
        "smokegrenade" => (Smoke, 45),
        "molotov" => (Molotov, 46),
        "decoy" => (Decoy, 47),
        "incgrenade" => (Incendiary, 48),
        _ => return None,
    })
}

fn death_weapon(name: &str) -> Option<u16> {
    firearm(name)
        .or_else(|| grenade(name).map(|(_, item)| item))
        .or_else(|| {
            Some(match name.strip_prefix("weapon_").unwrap_or(name) {
                "c4" => 49,
                "knife_t" => 59,
                "knife" => 42,
                "bayonet" => 500,
                "knife_css" => 503,
                "knife_flip" => 505,
                "knife_gut" => 506,
                "knife_karambit" => 507,
                "knife_m9_bayonet" => 508,
                "knife_tactical" => 509,
                "knife_falchion" => 512,
                "knife_survival_bowie" => 514,
                "knife_butterfly" => 515,
                "knife_push" => 516,
                "knife_cord" => 517,
                "knife_canis" => 518,
                "knife_ursus" => 519,
                "knife_gypsy_jackknife" => 520,
                "knife_outdoor" => 521,
                "knife_stiletto" => 522,
                "knife_widowmaker" => 523,
                "knife_skeleton" => 525,
                "knife_kukri" => 526,
                _ => return None,
            })
        })
}

#[derive(Default)]
pub(crate) struct CombatEvents {
    pub hurt: Vec<ReplayHurtEvent>,
    pub death: Vec<ReplayDeathEvent>,
    pub throws: Vec<ReplayGrenadeThrowEvent>,
}

fn roster_player<'a>(
    event: &'a GameEvent,
    field: &str,
    has_player: &impl Fn(&str) -> bool,
) -> Option<&'a str> {
    event_text(event, field).filter(|id| has_player(id))
}

fn eligible<'a>(
    event: &'a GameEvent,
    [first, last]: [u64; 2],
    has_player: &impl Fn(&str) -> bool,
) -> Option<(u64, &'a str)> {
    let tick = u64::try_from(event.tick)
        .ok()
        .filter(|tick| (first..=last).contains(tick))?;
    Some((tick, roster_player(event, "user_steamid", has_player)?))
}

pub(crate) fn collect(
    events: &[GameEvent],
    bounds: [u64; 2],
    has_player: impl Fn(&str) -> bool,
) -> CombatEvents {
    let mut result = CombatEvents::default();
    let mut lethal_hitgroups = HashMap::new();
    for event in events.iter().filter(|event| event.name == "player_hurt") {
        let Some((tick, victim)) = eligible(event, bounds, &has_player) else {
            continue;
        };
        let Some(group) = hitgroup(event) else {
            continue;
        };
        let damage = |name| event_unsigned(event, name).and_then(|n| u16::try_from(n).ok());
        let (Some(damage), Some(armor_damage)) = (damage("dmg_health"), damage("dmg_armor")) else {
            continue;
        };
        let attacker_id = roster_player(event, "attacker_steamid", &has_player);
        if event_unsigned(event, "health") == Some(0) {
            lethal_hitgroups
                .entry((tick, victim, attacker_id))
                .and_modify(|previous| {
                    if *previous != Some(group) {
                        *previous = None;
                    }
                })
                .or_insert(Some(group));
        }
        result.hurt.push(ReplayHurtEvent {
            tick,
            victim_player_id: victim.to_owned(),
            attacker_player_id: attacker_id.map(str::to_owned),
            hitgroup: group,
            damage,
            armor_damage,
            headshot: group == 1,
        });
    }
    for event in events {
        match event.name.as_str() {
            "player_death" => {
                let Some((tick, victim)) = eligible(event, bounds, &has_player) else {
                    continue;
                };
                let attacker_id = roster_player(event, "attacker_steamid", &has_player);
                let hitgroup = hitgroup(event).or_else(|| {
                    lethal_hitgroups
                        .get(&(tick, victim, attacker_id))
                        .copied()
                        .flatten()
                });
                result.death.push(ReplayDeathEvent {
                    tick,
                    victim_player_id: victim.to_owned(),
                    attacker_player_id: attacker_id.map(str::to_owned),
                    weapon_item: event_text(event, "weapon").and_then(death_weapon),
                    hitgroup,
                    headshot: event_bool(event, "headshot").unwrap_or(hitgroup == Some(1)),
                    penetrated: event_unsigned(event, "penetrated")
                        .and_then(|n| u8::try_from(n).ok())
                        .unwrap_or_default(),
                    noscope: event_bool(event, "noscope").unwrap_or(false),
                    throughsmoke: event_bool(event, "thrusmoke").unwrap_or(false),
                    ragdoll: None,
                    dropped_weapons: Vec::new(),
                });
            }
            "grenade_thrown" => {
                let Some((tick, player)) = eligible(event, bounds, &has_player) else {
                    continue;
                };
                let Some((kind, item)) = event_text(event, "weapon").and_then(grenade) else {
                    continue;
                };
                let strength = match event_field(event, "user_m_flThrowStrength") {
                    Some(Variant::F32(value))
                        if (0.0..=1.0).contains(value)
                            && event_unsigned(event, "user_item_def_idx")
                                == Some(u32::from(item)) =>
                    {
                        Some(*value)
                    }
                    _ => None,
                };
                result.throws.push(ReplayGrenadeThrowEvent {
                    tick,
                    player_id: player.to_owned(),
                    kind,
                    strength,
                });
            }
            _ => (),
        }
    }
    result.hurt.sort_by_key(|event| event.tick);
    result.death.sort_by_key(|event| event.tick);
    result.throws.sort_by_key(|event| event.tick);
    result
}
