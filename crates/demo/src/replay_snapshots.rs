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
        .chain(["replay_equipment", "flash_duration", "flash_max_alpha"])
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
    let mut ids = Vec::with_capacity(PROPERTIES.len());
    for name in PROPERTIES {
        ids.push(
            property_ids
                .get(name)
                .copied()
                .ok_or_else(|| DemoError::Parse(format!("replay property {name} is absent")))?,
        );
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
        let selected: [Option<&PropColumn>; PROPERTIES.len()] =
            std::array::from_fn(|index| columns.get(&ids[index]));
        let column = |property: usize| selected[property];
        let optional_column = |name: &str| property_ids.get(name).and_then(|id| columns.get(id));
        let motion_columns = MOTION_PROPERTIES.map(optional_column);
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
            let Some(side) = integer_at(column(8), index).and_then(ReplaySide::from_team_num)
            else {
                continue;
            };
            let number = |property: usize| {
                finite_at(column(property), index).map_err(|_| {
                    DemoError::Parse(format!(
                        "{} is absent for {steam_id} at tick {tick}",
                        PROPERTIES[property]
                    ))
                })
            };
            let position = [number(0)?, number(1)?, number(2)?];
            let yaw = number(3)?;
            let pitch = number(4)?;
            if position.iter().any(|value| value.abs() > 1_000_000.0)
                || yaw.abs() > 360.0
                || pitch.abs() > 360.0
            {
                return Err(DemoError::Parse(
                    "replay snapshot is outside spatial bounds".to_owned(),
                ));
            }
            let bounded = |property, maximum| {
                integer_at(column(property), index)
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value <= maximum)
                    .ok_or_else(|| {
                        DemoError::Parse(format!(
                            "{} is absent or invalid for {steam_id} at tick {tick}",
                            PROPERTIES[property]
                        ))
                    })
            };
            let active_weapon_name = string_at(column(13), index)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if active_weapon_name
                .as_ref()
                .is_some_and(|value| value.len() > 128 || value.chars().any(char::is_control))
            {
                return Err(DemoError::Parse("invalid replay weapon name".to_owned()));
            }
            let inventory = equipment_rows
                .and_then(|rows| rows.get(index))
                .and_then(|words| {
                    if let Some((previous, inventory)) = &previous_equipment
                        && previous == &words.as_slice()
                    {
                        return Option::clone(inventory);
                    }
                    let inventory = decode_equipment(words).map(Arc::new);
                    previous_equipment = Some((words.as_slice(), inventory.clone()));
                    inventory
                });
            let weapon_paint = inventory
                .as_ref()
                .and_then(|equipment| equipment.weapons.iter().find(|weapon| weapon.active))
                .and_then(ReplayInventoryItem::paint)
                .or_else(|| paint_at(column(18), column(19), column(20), index));
            let mut motion = read_motion(motion_columns, index);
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
                health: bounded(5, 200)?,
                armor: bounded(6, 200)?,
                life_state: bounded(7, 255)?,
                money: bounded(9, 100_000)?,
                current_equipment_value: bounded(10, 100_000)?,
                round_start_equipment_value: bounded(11, 100_000)?,
                has_helmet: bool_at(column(12), index)?,
                active_weapon_name,
                input: unsigned_at(column(14), index).map(input_from_mask),
                character: unsigned_at(column(15), index)
                    .filter(|character| !matches!(character, 0 | 65_535))
                    .and_then(|character| u16::try_from(character).ok()),
                duck: duck_at(column(16), index).ok_or_else(|| {
                    DemoError::Parse(format!(
                        "duck amount is absent or outside 0..=1 for {steam_id} at tick {tick}"
                    ))
                })?,
                weapon_item: unsigned_at(column(17), index)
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

fn read_motion(
    columns: [Option<&PropColumn>; MOTION_PROPERTIES.len()],
    index: usize,
) -> ReplayMotion {
    let [
        airborne,
        defusing,
        planting,
        reloading,
        scope,
        zoom,
        camera_fov,
        base_fov,
        move_type,
        silencer,
        bolt,
        pin,
        strength,
        ammo,
        weapon_handle,
        predictable,
        unpredictable,
        legacy,
        camera_punch,
        duck_view,
        view_offset,
        handedness,
        viewmodel_fov,
        pawn_handle,
    ] = columns;

    let fov = |column| {
        unsigned_at(column, index)
            .and_then(|fov| u8::try_from(fov).ok())
            .filter(|fov| (1..=180).contains(fov))
    };
    let scoped = bool_at(scope, index).unwrap_or(false);
    // m_iFOV is the camera target. m_iDesiredFOV is the controller's base.
    let fov_override = fov(camera_fov)
        .or_else(|| fov(base_fov))
        .filter(|&fov| fov != 90 || scoped);
    let handle = |column| {
        unsigned_at(column, index)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| vibe_cs_domain::valid_replay_weapon_entity(value))
    };
    let aim = match (
        vector_at(predictable, index),
        vector_at(unpredictable, index),
    ) {
        (None, None) => vector_at(legacy, index).unwrap_or_default(),
        (predictable, unpredictable) => {
            let a = predictable.unwrap_or_default();
            let b = unpredictable.unwrap_or_default();
            std::array::from_fn(|axis| a[axis] + b[axis])
        }
    };
    let eye_offset_z = vector_at(view_offset, index)
        .map(|offset| offset[2])
        .filter(|z| (1.0..=128.0).contains(z))
        .or_else(|| {
            float_at(duck_view, index)
            // The movement field is a delta relative to the 64-unit standing eye height.
            .filter(|z| (-18.0..=0.0).contains(z)).map(|z| 64.0 + z)
        });

    ReplayMotion {
        reloading: bool_at(reloading, index).ok(),
        airborne: bool_at(airborne, index).ok(),
        defusing: bool_at(defusing, index).unwrap_or(false),
        planting: bool_at(planting, index).unwrap_or(false),
        scoped,
        zoom_level: unsigned_at(zoom, index)
            .filter(|&zoom| zoom <= 2)
            .and_then(|zoom| u8::try_from(zoom).ok())
            .unwrap_or_default(),
        fov_override,
        on_ladder: integer_at(move_type, index) == Some(MOVETYPE_LADDER),
        silencer_on: bool_at(silencer, index).ok(),
        needs_bolt_action: bool_at(bolt, index).unwrap_or(false),
        pin_pulled: bool_at(pin, index).unwrap_or(false),
        throw_strength: float_at(strength, index).filter(|value| (0.0..=1.0).contains(value)),
        active_weapon_ammo: unsigned_at(ammo, index).and_then(|value| u16::try_from(value).ok()),
        active_weapon_entity: handle(weapon_handle),
        pawn_entity: handle(pawn_handle),
        aim_punch_pitch: aim[0].clamp(-256.0, 255.992_19),
        aim_punch_yaw: aim[1].clamp(-256.0, 255.992_19),
        view_punch: vector_at(camera_punch, index),
        eye_offset_z,
        left_handed: bool_at(handedness, index).ok(),
        viewmodel_fov: float_at(viewmodel_fov, index).filter(|value| (1.0..=180.0).contains(value)),
        ..ReplayMotion::default()
    }
}

fn decode_equipment(words: &[u32]) -> Option<ReplayInventory> {
    let (header, mut words) = words.split_first_chunk::<3>()?;
    let mesh_group_mask = (header[0] == 1)
        .then(|| format!("{:x}", (u64::from(header[2]) << 32) | u64::from(header[1])));
    let mut equipment = ReplayInventory {
        weapons: Vec::new(),
        glove: None,
        mesh_group_mask,
    };
    while !words.is_empty() {
        let (&[item, flags, attribute_count, name_len], rest) = words.split_first_chunk::<4>()?;
        let (raw_attrs, rest) = rest.split_at_checked(attribute_count as usize * 2)?;
        let (raw_name, rest) = rest.split_at_checked(name_len as usize)?;
        words = rest;
        let attributes = raw_attrs.as_chunks::<2>().0.to_vec();
        let name = (!raw_name.is_empty()).then(|| {
            String::from_utf8_lossy(
                &raw_name
                    .iter()
                    .map(|word| word.to_le_bytes()[0])
                    .collect::<Vec<_>>(),
            )
            .into_owned()
        });
        let appearance = ReplayInventoryItem {
            item: u16::try_from(item).ok()?,
            active: flags == 1,
            attributes,
            name,
        };
        if flags == 2 {
            equipment.glove = Some(appearance);
        } else {
            equipment.weapons.push(appearance);
        }
    }
    Some(equipment)
}

#[cfg(test)]
mod equipment_tests {
    use super::*;

    #[test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR and the Cologne final Mirage demo"]
    fn mirage_combat_packets_at_palace() {
        const VISIBLE: [(u64, &str); 4] = [
            (76_561_197_960_690_195, "FalleN"),
            (76_561_198_058_500_492, "KSCERATO"),
            (76_561_198_134_401_925, "YEKINDAR"),
            (76_561_197_996_678_278, "TeSeS"),
        ];
        let directory =
            std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
        let bytes = std::fs::read(directory.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
        let ticks =
            demoparser::first_pass::frameparser::FrameParser::packet_ticks(&bytes, 2_000_000)
                .unwrap()
                .into_iter()
                .filter(|tick| (47280..=47800).contains(tick))
                .map(|tick| u64::try_from(tick).unwrap())
                .collect::<Vec<_>>();
        let sample = read_player_snapshots(
            &bytes,
            &ticks,
            &[],
            &ParseCancellation::default(),
            8192,
            64.,
        )
        .unwrap();
        assert_eq!(
            sample
                .combat
                .death
                .iter()
                .map(|death| death.tick)
                .collect::<Vec<_>>(),
            [47281, 47335, 47770],
        );
        for death in &sample.combat.death {
            println!("{death:?}");
            let physics = death.ragdoll.as_ref().expect("killing-packet evidence");
            let player = death.victim_player_id.parse::<u64>().unwrap();
            let victim = sample
                .players
                .iter()
                .find(|row| row.tick == death.tick && row.steam_id == player)
                .unwrap();
            assert_eq!(physics.victim_position.map(f64::from), victim.position);
            assert!(physics.ragdoll_origin.is_some());
            assert!(physics.ragdoll_velocity.is_some());
            assert!(physics.ragdoll_force.is_some() && !physics.force_is_direction);
            assert!(physics.death_yaw.is_some());
            assert!(physics.death_pose.is_none() && physics.death_frame.is_none());
        }
        for hurt in &sample.combat.hurt {
            println!("{hurt:?}");
        }
        for fire in &sample.fires {
            if (47400..=47800).contains(&fire.tick) {
                println!("{fire:?}");
            }
        }
        for row in &sample.players {
            let Some((_, name)) = VISIBLE.iter().find(|(id, _)| *id == row.steam_id) else {
                continue;
            };
            println!(
                "{} {} {} alive={} hp={} pos={:?} yaw={} pitch={} duck={} item={:?} active={:?} flash={}",
                row.tick,
                name,
                row.side.as_str(),
                row.life_state == 0 && row.health > 0,
                row.health,
                row.position,
                row.yaw,
                row.pitch,
                row.duck,
                row.weapon_item,
                row.motion.active_weapon_entity,
                row.motion.flash_remaining,
            );
        }
        let before = sample
            .players
            .iter()
            .find(|row| row.tick == 47769 && row.steam_id == VISIBLE[3].0)
            .unwrap();
        let killed = sample
            .players
            .iter()
            .find(|row| row.tick == 47770 && row.steam_id == VISIBLE[3].0)
            .unwrap();
        assert_eq!(
            (
                before.health,
                before.weapon_item,
                before.motion.flash_remaining
            ),
            (79, Some(16), 0.0)
        );
        assert_eq!(
            (
                killed.health,
                killed.weapon_item,
                killed.motion.flash_remaining
            ),
            (0, None, 0.0)
        );
        assert!(
            sample
                .combat
                .hurt
                .iter()
                .any(|hurt| hurt.tick == 47770 && hurt.headshot && hurt.damage == 142)
        );
        let native = sample
            .combat
            .death
            .last()
            .unwrap()
            .ragdoll
            .as_ref()
            .unwrap();
        assert_eq!(
            native.ragdoll_origin,
            Some([-500.15933, -1324.3193, -159.96875])
        );
        assert_eq!(
            native.ragdoll_force,
            Some([29854.664, -9045.922, 557.04205])
        );
        assert_eq!(native.force_bone, Some(7));
    }

    #[test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR and the Cologne final Mirage demo"]
    fn mirage_equipment_keeps_definition_ids_from_live_entities() {
        let directory =
            std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
        let bytes = std::fs::read(directory.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
        let ticks = select_snapshot_ticks(&bytes, &[1733, 7500]).unwrap();
        let sample = read_player_snapshots(
            &bytes,
            &ticks,
            &[],
            &ParseCancellation::default(),
            1024,
            64.,
        )
        .unwrap();
        assert!(sample.traces.iter().any(|trace| trace.tick == 2598
            && trace.start.map(f32::to_bits)
                == [-715.70154, -2114.8218, -133.29039].map(f32::to_bits)
            && trace.end.map(f32::to_bits)
                == [-606.5158, -352.62085, -104.38927].map(f32::to_bits)));
        let samples = sample.players;
        let equipment = samples
            .iter()
            .filter_map(|sample| sample.inventory.as_ref())
            .collect::<Vec<_>>();
        let attributes = equipment
            .iter()
            .flat_map(|look| &look.weapons)
            .flat_map(|weapon| &weapon.attributes);
        assert!(attributes.clone().any(|&pair| pair == [113, 5342]));
        assert!(attributes.clone().any(|&pair| pair == [299, 24]));
        assert!(attributes.clone().any(|&pair| pair == [80, 10_343]));
        assert!(equipment.iter().any(|look| {
            look.weapons
                .iter()
                .any(|weapon| !weapon.active && weapon.paint().is_some())
        }));
        assert!(
            equipment
                .iter()
                .any(|look| look.mesh_group_mask.as_deref() == Some("2"))
        );
        assert!(
            equipment.iter().any(|look| look
                .glove
                .as_ref()
                .is_some_and(|glove| glove.item == 5034
                    && glove.attributes.contains(&[6, 1440.0_f32.to_bits()])))
        );
    }
}

fn float_at(column: Option<&PropColumn>, index: usize) -> Option<f32> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::F32(values)) => values.get(index).copied().flatten(),
        _ => None,
    }
}

const MOVETYPE_LADDER: i64 = 9;

fn vector_at(column: Option<&PropColumn>, index: usize) -> Option<[f32; 3]> {
    let Some(VarVec::XYZVec(values)) = column?.data.as_ref() else {
        return None;
    };
    values.get(index).copied().flatten().filter(|values| {
        values
            .iter()
            .all(|value| (-256.0..=255.992_19).contains(value))
    })
}

fn duck_at(column: Option<&PropColumn>, index: usize) -> Option<f32> {
    float_at(column, index).filter(|duck| (0.0..=1.0).contains(duck))
}

/// A paint needs a non-zero kit and a finite wear; the seed attribute is
/// already floored to an integer by the parser (0 when absent).
fn paint_at(
    kit: Option<&PropColumn>,
    seed: Option<&PropColumn>,
    wear: Option<&PropColumn>,
    index: usize,
) -> Option<ReplayPaint> {
    let kit = unsigned_at(kit, index)
        .filter(|kit| *kit != 0)
        .and_then(|kit| u32::try_from(kit).ok())?;
    let wear = float_at(wear, index).filter(|wear| (0.0..=1.0).contains(wear))?;
    let seed = unsigned_at(seed, index).and_then(|seed| u32::try_from(seed).ok())?;
    Some(ReplayPaint { kit, seed, wear })
}

pub(crate) fn input_from_mask(mask: u64) -> ReplayInputState {
    let bit = |index: u32| mask & (1_u64 << index) != 0_u64;
    ReplayInputState {
        forward: bit(3),
        left: bit(9),
        backward: bit(4),
        right: bit(10),
        jump: bit(1),
        crouch: bit(2),
        walk: bit(17) || bit(18),
        reload: bit(13),
        fire: bit(0),
        secondary_fire: bit(11),
    }
}

pub(crate) fn unsigned_at(column: Option<&PropColumn>, index: usize) -> Option<u64> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::U64(values)) => values.get(index).copied().flatten(),
        Some(VarVec::U32(values)) => values.get(index).copied().flatten().map(u64::from),
        Some(VarVec::I32(values)) => values
            .get(index)
            .copied()
            .flatten()
            .and_then(|value| u64::try_from(value).ok()),
        _ => None,
    }
}

pub(crate) fn integer_at(column: Option<&PropColumn>, index: usize) -> Option<i64> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::I32(values)) => values.get(index).copied().flatten().map(i64::from),
        _ => unsigned_at(column, index).and_then(|value| i64::try_from(value).ok()),
    }
}

pub(crate) fn finite_at(column: Option<&PropColumn>, index: usize) -> DemoResult<f64> {
    let value = match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::F32(values)) => values.get(index).copied().flatten().map(f64::from),
        Some(VarVec::I32(values)) => values.get(index).copied().flatten().map(f64::from),
        Some(VarVec::U32(values)) => values.get(index).copied().flatten().map(f64::from),
        _ => None,
    };
    value
        .filter(|value| value.is_finite())
        .ok_or_else(|| DemoError::Parse("required replay numeric field is absent".to_owned()))
}

pub(crate) fn string_at(column: Option<&PropColumn>, index: usize) -> Option<&str> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::String(values)) => values.get(index)?.as_deref(),
        Some(VarVec::StrDict(dict)) => (index < dict.codes.len())
            .then(|| dict.get(index))
            .flatten(),
        _ => None,
    }
}

fn bool_at(column: Option<&PropColumn>, index: usize) -> DemoResult<bool> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::Bool(values)) => values
            .get(index)
            .copied()
            .flatten()
            .ok_or_else(|| DemoError::Parse("required replay boolean is absent".to_owned())),
        _ => Err(DemoError::Parse(
            "required replay boolean is absent".to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packets(ticks: &[u8]) -> Vec<u8> {
        let mut bytes = b"PBDEMS2\0".to_vec();
        bytes.resize(16, 0);
        for tick in ticks {
            bytes.extend([7, *tick, 1, 0]);
        }
        bytes.extend([0, 100, 0]);
        bytes
    }
    #[test]
    fn nominal_ticks_align_to_real_packets_and_large_holes_stay_explicit() {
        assert_eq!(
            select_snapshot_ticks(&packets(&[10, 12]), &[10, 11, 12]).unwrap(),
            [10, 12]
        );
        assert!(select_snapshot_ticks(&packets(&[10, 90]), &[10, 50, 90]).is_err());
    }
}
