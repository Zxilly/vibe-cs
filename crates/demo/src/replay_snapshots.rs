//! One selected-tick player snapshot reader for whole-match and round replay.
use std::{collections::HashSet, sync::Arc};

use ahash::AHashMap;
use demoparser::{
    first_pass::{
        parser_settings::{ParserInputs, rm_user_friendly_names},
        prop_controller::TICK_ID,
    },
    parse_demo::{Parser, ParserResourceOptions, ParsingMode},
    second_pass::{
        parser_settings::create_huffman_lookup_table,
        variants::{PropColumn, VarVec},
    },
};
use vibe_cs_domain::{
    ReplayInputState, ReplayInventory, ReplayInventoryItem, ReplayMotion, ReplayPaint, ReplaySide,
};

use crate::{
    DemoError, DemoResult, ParseCancellation,
    demoparser_backend::{parser_decode_error, parser_resource_policy_error},
};

mod columns;
#[cfg(test)]
mod tests;

#[cfg(test)]
use self::columns::decode_equipment;
use self::columns::{
    MotionColumns, PlayerSnapshotColumns, bool_at, duck_at, float_at, optional_bool_at, paint_at,
    read_equipment, read_motion,
};
pub(crate) use self::columns::{finite_at, input_from_mask, integer_at, string_at, unsigned_at};

const PROPERTIES: [&str; 21] = [
    "X",
    "Y",
    "Z",
    "yaw",
    "pitch",
    "health",
    "armor",
    "life_state",
    "team_num",
    "balance",
    "current_equip_value",
    "round_start_equip_value",
    "has_helmet",
    "active_weapon_name",
    "buttons",
    "CCSPlayerController.m_nPawnCharacterDefIndex",
    "duck_amount",
    "item_def_idx",
    "weapon_skin_id",
    "weapon_paint_seed",
    "weapon_float",
];

// The parser resolves full pawn-service paths and concrete weapon leaves directly.
// A field missing from a recording's serializers stays nullable.
const MOTION_PROPERTIES: [&str; 24] = [
    "is_airborne",
    "is_defusing",
    "replay_planting",
    "is_in_reload",
    "is_scoped",
    "zoom_lvl",
    "CCSPlayerPawn.CCSPlayer_CameraServices.m_iFOV",
    "fov",
    "move_type",
    "is_silencer_on",
    "needs_bolt_action",
    "m_bPinPulled",
    "m_flThrowStrength",
    "active_weapon_ammo",
    "active_weapon",
    "CCSPlayerPawn.CCSPlayer_AimPunchServices.m_predictableBaseAngle",
    "CCSPlayerPawn.CCSPlayer_AimPunchServices.m_unpredictableBaseAngle",
    "aim_punch_angle",
    "CCSPlayerPawn.CCSPlayer_CameraServices.m_vecCsViewPunchAngle",
    "CCSPlayerPawn.CCSPlayer_MovementServices.m_flDuckViewOffset",
    "CCSPlayerPawn.m_vecViewOffset",
    "CCSPlayerPawn.m_bLeftHanded",
    "CCSPlayerPawn.m_flViewmodelFOV",
    "CCSPlayerController.m_hPlayerPawn",
];

#[derive(Debug)]
pub(crate) struct PlayerSnapshot {
    pub steam_id: u64,
    pub tick: u64,
    pub side: ReplaySide,
    pub position: [f64; 3],
    pub yaw: f64,
    pub pitch: f64,
    pub health: u32,
    pub armor: u32,
    pub life_state: u32,
    pub money: u32,
    pub current_equipment_value: u32,
    pub round_start_equipment_value: u32,
    pub has_helmet: bool,
    pub active_weapon_name: Option<String>,
    pub input: Option<ReplayInputState>,
    pub character: Option<u16>,
    pub duck: f32,
    pub weapon_item: Option<u16>,
    pub weapon_paint: Option<ReplayPaint>,
    pub motion: ReplayMotion,
    pub inventory: Option<Arc<ReplayInventory>>,
}

pub(crate) fn select_snapshot_ticks(bytes: &[u8], requested: &[u64]) -> DemoResult<Vec<u64>> {
    let packets = demoparser::first_pass::frameparser::FrameParser::packet_ticks(bytes, 2_000_000)
        .map_err(parser_decode_error)?;
    let Some((start, end)) = requested.first().zip(requested.last()) else {
        return Ok(Vec::new());
    };
    let available = packets
        .into_iter()
        .filter_map(|tick| u64::try_from(tick).ok())
        .filter(|tick| (*start..=*end).contains(tick))
        .collect::<Vec<_>>();
    let mut selected = std::collections::BTreeSet::new();
    for tick in requested {
        let next = available.partition_point(|candidate| candidate < tick);
        let candidate = [
            next.checked_sub(1).and_then(|index| available.get(index)),
            available.get(next),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|candidate| candidate.abs_diff(*tick));
        let Some(candidate) = candidate.filter(|candidate| candidate.abs_diff(*tick) <= 16) else {
            return Err(DemoError::Unavailable {
                capability: "replay",
                reason: format!("no actual Demo packet within 16 ticks of sample {tick}"),
            });
        };
        selected.insert(*candidate);
    }
    Ok(selected.into_iter().collect())
}

pub(crate) struct ReplaySnapshots {
    pub players: Vec<PlayerSnapshot>,
    pub fires: Vec<vibe_cs_domain::ReplayWeaponFire>,
    pub traces: Vec<vibe_cs_domain::ReplayBulletTrace>,
    pub combat: crate::replay_combat::CombatEvents,
    pub dynamic_props: Vec<vibe_cs_domain::ReplayDynamicProp>,
}

pub(crate) fn read_player_snapshots(
    bytes: &[u8],
    ticks: &[u64],
    players: &[u64],
    cancellation: &ParseCancellation,
    maximum_rows: usize,
    tick_rate: f64,
) -> DemoResult<ReplaySnapshots> {
    cancellation.check()?;
    let friendly = PROPERTIES
        .into_iter()
        .chain(MOTION_PROPERTIES)
        .chain([
            "has_defuser",
            "replay_equipment",
            "flash_duration",
            "flash_max_alpha",
        ])
        .map(str::to_owned)
        .collect();
    let properties = rm_user_friendly_names(&friendly)
        .map_err(|error| DemoError::Parse(format!("replay properties: {error}")))?;
    let huffman = create_huffman_lookup_table();
    let inputs = ParserInputs {
        real_name_to_og_name: properties.iter().cloned().zip(friendly).collect(),
        wanted_player_props: properties,
        wanted_players: players.to_vec(),
        wanted_ticks: ticks
            .iter()
            .map(|tick| {
                i32::try_from(*tick)
                    .map_err(|_| DemoError::Parse("replay tick exceeds parser range".to_owned()))
            })
            .collect::<DemoResult<_>>()?,
        wanted_other_props: Vec::new(),
        wanted_prop_states: AHashMap::default(),
        wanted_events: vec![
            "weapon_fire".into(),
            "bullet_trace_origin".into(),
            "bullet_trace".into(),
            "replay_flash".into(),
            "player_hurt".into(),
            "player_death".into(),
            "grenade_thrown".into(),
            "replay_map_prop".into(),
            "entity_killed".into(),
            "round_start".into(),
        ],
        parse_ents: true,
        parse_projectiles: false,
        parse_grenades: false,
        parse_weapons: false,
        vector_props_as_lists: false,
        only_header: true,
        only_convars: false,
        huffman_lookup_table: &huffman,
        order_by_steamid: true,
        list_props: false,
        fallback_bytes: None,
    };
    let mut parser = Parser::with_resource_options(
        inputs,
        ParsingMode::Normal,
        ParserResourceOptions {
            max_game_events: 100_000,
            max_collected_rows: maximum_rows,
            ..ParserResourceOptions::default()
        },
    )
    .map_err(parser_resource_policy_error)?;
    let output = parser.parse_demo(bytes).map_err(parser_decode_error)?;
    cancellation.check()?;
    let property_ids = output
        .prop_controller
        .prop_infos
        .iter()
        .map(|info| (info.prop_friendly_name.as_str(), info.id))
        .collect::<AHashMap<_, _>>();
    for name in PROPERTIES {
        if !property_ids.contains_key(name) {
            return Err(DemoError::Parse(format!(
                "replay property {name} is absent"
            )));
        }
    }
    let requested = ticks.iter().copied().collect::<HashSet<_>>();
    let flashes = crate::replay_flash::collect(&output.game_events, tick_rate);
    let mut snapshots = Vec::new();
    for (steam_id, columns) in &output.df_per_player {
        if *steam_id == 0 {
            continue;
        }
        let Some(VarVec::I32(observed_ticks)) = columns
            .get(&TICK_ID)
            .and_then(|column| column.data.as_ref())
        else {
            return Err(DemoError::Parse("replay tick column is absent".to_owned()));
        };
        let optional_column = |name: &str| property_ids.get(name).and_then(|id| columns.get(id));
        let cols = PlayerSnapshotColumns::resolve(&property_ids, columns);
        let motion_columns = MotionColumns::resolve(&property_ids, columns);
        let player_flashes = flashes.get(steam_id).map_or(&[][..], Vec::as_slice);
        let flash_duration = optional_column("flash_duration");
        let equipment_rows =
            optional_column("replay_equipment").and_then(|column| match column.data.as_ref()? {
                VarVec::U32Vec(values) => Some(values),
                _ => None,
            });
        let mut previous_equipment = None;
        for (index, tick) in observed_ticks.iter().enumerate() {
            let Some(tick) = tick.and_then(|tick| u64::try_from(tick).ok()) else {
                continue;
            };
            if !requested.contains(&tick) {
                continue;
            }
            let Some(side) = integer_at(cols.team_num, index).and_then(ReplaySide::from_team_num)
            else {
                continue;
            };
            let number = |col: Option<&PropColumn>, label: &str| {
                finite_at(col, index).map_err(|_| {
                    DemoError::Parse(format!("{label} is absent for {steam_id} at tick {tick}"))
                })
            };
            let position = [
                number(cols.x, "X")?,
                number(cols.y, "Y")?,
                number(cols.z, "Z")?,
            ];
            let yaw = number(cols.yaw, "yaw")?;
            let pitch = number(cols.pitch, "pitch")?;
            if position.iter().any(|value| value.abs() > 1_000_000.0)
                || yaw.abs() > 360.0
                || pitch.abs() > 360.0
            {
                return Err(DemoError::Parse(
                    "replay snapshot is outside spatial bounds".to_owned(),
                ));
            }
            let bounded = |col: Option<&PropColumn>, label: &str, maximum: u32| {
                integer_at(col, index)
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value <= maximum)
                    .ok_or_else(|| {
                        DemoError::Parse(format!(
                            "{label} is absent or invalid for {steam_id} at tick {tick}"
                        ))
                    })
            };
            let active_weapon_name = string_at(cols.active_weapon_name, index)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if active_weapon_name
                .as_ref()
                .is_some_and(|value| value.len() > 128 || value.chars().any(char::is_control))
            {
                return Err(DemoError::Parse("invalid replay weapon name".to_owned()));
            }
            let has_defuser = if side == ReplaySide::Ct {
                optional_bool_at(cols.has_defuser, index)
            } else {
                Some(false)
            };
            let words = equipment_rows
                .and_then(|rows| rows.get(index))
                .map(Vec::as_slice);
            let equipment_key = (words, has_defuser);
            let inventory = match &previous_equipment {
                Some((previous, inventory)) if *previous == equipment_key => {
                    Option::clone(inventory)
                }
                _ => {
                    let inventory = read_equipment(words, has_defuser).map(Arc::new);
                    previous_equipment = Some((equipment_key, inventory.clone()));
                    inventory
                }
            };
            let weapon_paint = inventory
                .as_ref()
                .and_then(|equipment| equipment.weapons.iter().find(|weapon| weapon.active))
                .and_then(ReplayInventoryItem::paint)
                .or_else(|| {
                    paint_at(
                        cols.weapon_skin_id,
                        cols.weapon_paint_seed,
                        cols.weapon_float,
                        index,
                    )
                });
            let mut motion = read_motion(&motion_columns, index);
            if float_at(flash_duration, index).is_some_and(|duration| duration > 0.0) {
                let end = player_flashes.partition_point(|(start, _)| *start <= tick);
                if let Some(epoch) = player_flashes[..end].last().and_then(|&(_, epoch)| epoch) {
                    let remaining = epoch.remaining(tick, tick_rate);
                    if remaining > 0.0 {
                        motion.flash_remaining = remaining;
                        motion.flash_max_alpha = epoch.max_alpha;
                        motion.flash_onset_tick = Some(epoch.onset);
                    }
                }
            }
            snapshots.push(PlayerSnapshot {
                steam_id: *steam_id,
                tick,
                side,
                position,
                yaw,
                pitch,
                health: bounded(cols.health, "health", 200)?,
                armor: bounded(cols.armor, "armor", 200)?,
                life_state: bounded(cols.life_state, "life_state", 255)?,
                money: bounded(cols.balance, "balance", 100_000)?,
                current_equipment_value: bounded(
                    cols.current_equip_value,
                    "current_equip_value",
                    100_000,
                )?,
                round_start_equipment_value: bounded(
                    cols.round_start_equip_value,
                    "round_start_equip_value",
                    100_000,
                )?,
                has_helmet: bool_at(cols.has_helmet, index)?,
                active_weapon_name,
                input: unsigned_at(cols.buttons, index).map(input_from_mask),
                character: unsigned_at(cols.character_def, index)
                    .filter(|character| !matches!(character, 0 | 65_535))
                    .and_then(|character| u16::try_from(character).ok()),
                duck: duck_at(cols.duck_amount, index).ok_or_else(|| {
                    DemoError::Parse(format!(
                        "duck amount is absent or outside 0..=1 for {steam_id} at tick {tick}"
                    ))
                })?,
                weapon_item: unsigned_at(cols.item_def_idx, index)
                    .and_then(|item| u16::try_from(item).ok()),
                weapon_paint,
                motion,
                inventory,
            });
        }
    }
    snapshots.sort_unstable_by_key(|snapshot| (snapshot.tick, snapshot.steam_id));
    if snapshots
        .windows(2)
        .any(|pair| pair[0].tick == pair[1].tick && pair[0].steam_id == pair[1].steam_id)
    {
        return Err(DemoError::Parse(
            "duplicate selected-tick player snapshot".to_owned(),
        ));
    }
    let fires = crate::replay_weapon_fire::collect(&output.game_events);
    let replay_roster = snapshots
        .iter()
        .map(|sample| sample.steam_id)
        .collect::<HashSet<_>>();
    let (traces, mut combat, dynamic_props) = match (ticks.first(), ticks.last()) {
        (Some(&first), Some(&last)) => (
            crate::replay_bullet_traces::collect(&output.game_events, first, last, tick_rate),
            crate::replay_combat::collect(&output.game_events, [first, last], |id| {
                id.parse::<u64>()
                    .is_ok_and(|id| replay_roster.contains(&id))
            }),
            crate::replay_dynamic_props::collect(&output.game_events, [first, last])?,
        ),
        _ => (
            Vec::new(),
            crate::replay_combat::CombatEvents::default(),
            Vec::new(),
        ),
    };
    crate::replay_deaths::attach(bytes, &mut combat.death, tick_rate, cancellation)?;
    Ok(ReplaySnapshots {
        dynamic_props,
        players: snapshots,
        fires,
        traces,
        combat,
    })
}
