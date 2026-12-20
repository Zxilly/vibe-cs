use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use ahash::AHashMap;
use demoparser::{
    first_pass::{
        parser_settings::ParserInputs,
        prop_controller::{
            ENTITY_ID_ID, GRENADE_INCENDIARY, GRENADE_SERIAL_ID, GRENADE_TYPE_ID, GRENADE_X,
            GRENADE_Y, GRENADE_Z, SMOKE_COLOR, STEAMID_ID, TICK_ID,
        },
    },
    parse_demo::{Parser, ParserResourceOptions, ParsingMode, SmokeJournalUpdate},
    second_pass::{parser_settings::create_huffman_lookup_table, variants::VarVec},
};
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use vibe_cs_domain::{
    EventKind, REPLAY_MAX_EFFECT_RECORDS, REPLAY_MAX_FLAMES, ReplayProjectile, ReplaySmokeKeyframe,
    TimelineEvent,
};

use crate::{
    DemoError, DemoResult, ParseCancellation,
    demoparser_backend::{parser_decode_error, parser_resource_policy_error},
    replay_snapshots::{finite_at, string_at, unsigned_at},
};

mod decode;

use self::decode::{
    apply_native_inferno_boundaries, decode_smoke_lifetime, materialize, projectile_kind,
};

#[derive(Debug)]
pub(crate) struct UtilityEvents {
    pub events: Vec<TimelineEvent>,
    pub freeze_ends: Vec<u64>,
}

pub(crate) fn read_utility_events(
    bytes: &[u8],
    tick_rate: f64,
    cancellation: &ParseCancellation,
) -> DemoResult<UtilityEvents> {
    use crate::demoparser_backend::{collect_player_identities, convert_event};
    use demoparser::first_pass::parser_settings::rm_user_friendly_names;
    let friendly = ["X", "Y", "Z"].map(str::to_owned).to_vec();
    let props =
        rm_user_friendly_names(&friendly).map_err(|error| DemoError::Parse(error.to_string()))?;
    let huffman = create_huffman_lookup_table();
    let inputs = ParserInputs {
        real_name_to_og_name: props.iter().cloned().zip(friendly).collect(),
        wanted_player_props: props,
        wanted_players: Vec::new(),
        wanted_ticks: Vec::new(),
        wanted_other_props: Vec::new(),
        wanted_prop_states: AHashMap::default(),
        wanted_events: [
            "round_freeze_end",
            "smokegrenade_detonate",
            "smokegrenade_expired",
            "hegrenade_detonate",
            "flashbang_detonate",
            "inferno_startburn",
            "inferno_expire",
            "decoy_started",
            "decoy_detonate",
            "bomb_planted",
            "bomb_defused",
            "bomb_exploded",
        ]
        .map(str::to_owned)
        .to_vec(),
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
    let mut parser = Parser::with_resource_options(
        inputs,
        ParsingMode::Normal,
        ParserResourceOptions {
            max_game_events: 100_000,
            max_collected_rows: 0,
            ..ParserResourceOptions::default()
        },
    )
    .map_err(parser_resource_policy_error)?;
    let output = parser.parse_demo(bytes).map_err(parser_decode_error)?;
    cancellation.check()?;
    let identities = collect_player_identities(
        &output.player_md,
        &output.roster,
        &output.game_events,
        &output.player_userids,
    );
    let mut result = UtilityEvents {
        events: Vec::new(),
        freeze_ends: Vec::new(),
    };
    for (sequence, event) in output.game_events.into_iter().enumerate() {
        if event.name == "round_freeze_end" {
            if let Ok(tick) = u64::try_from(event.tick) {
                result.freeze_ends.push(tick);
            }
            continue;
        }
        let kind = match event.name.as_str() {
            "bomb_planted" => EventKind::BombPlant,
            "bomb_defused" => EventKind::BombDefuse,
            "bomb_exploded" => EventKind::BombExplode,
            _ => EventKind::Grenade,
        };
        let raw = convert_event(sequence as u64, event);
        result.events.push(crate::engine::timeline_event(
            &raw,
            kind,
            tick_rate,
            &identities,
        ));
    }
    Ok(result)
}

#[derive(Debug)]
struct Sample {
    tick: u64,
    entity: u64,
    serial: u64,
    owner: Option<String>,
    kind: String,
    position: [f64; 3],
    angles: Option<[f32; 3]>,
}

#[derive(Debug)]
pub(crate) struct InfernoSample {
    pub incendiary: Option<bool>,
    pub serial: u64,
    pub start_tick: Option<u64>,
    pub positions: Vec<[f64; 3]>,
}

/// Ordered key `(tick, entity)` for per-tick inferno and smoke-color maps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct TickEntity {
    pub tick: u64,
    pub entity: u64,
}

/// Ordered key `(entity, serial)` identifying a single projectile entity lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct EntitySerial {
    pub entity: u64,
    pub serial: u64,
}

/// Burning `CInferno` samples keyed by [`TickEntity`].
pub(crate) type InfernoFlames = BTreeMap<TickEntity, InfernoSample>;

#[derive(Debug)]
pub(crate) struct SmokeVolume {
    pub origin: [f64; 3],
    pub field: Option<Arc<[ReplaySmokeKeyframe]>>,
    pub serial: u64,
    pub owner: Option<String>,
    pub observed_until: u64,
}

pub(crate) type SmokeVolumes = HashMap<u64, BTreeMap<u64, SmokeVolume>>;

#[derive(Default)]
struct DecodedSmoke {
    volumes: BTreeMap<u64, SmokeVolume>,
    effects: Vec<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct SmokeEvidence {
    pub volumes: SmokeVolumes,
    /// Native colors keyed by [`TickEntity`].
    pub colors: HashMap<TickEntity, [u8; 3]>,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "channels are rounded and validated to the unsigned byte range"
)]
fn smoke_rgb(color: [f32; 3]) -> Option<[u8; 3]> {
    color
        .iter()
        .all(|channel| (0.0..=255.0).contains(channel))
        .then(|| color.map(|channel| channel.round() as u8))
}

/// Everything the one projectile pass observes at the selected ticks.
#[derive(Debug)]
pub(crate) struct ProjectileEvidence {
    pub flights: BTreeMap<u64, Vec<ReplayProjectile>>,
    pub flames: InfernoFlames,
    pub smoke: SmokeEvidence,
}

pub(crate) fn read_projectiles(
    bytes: &[u8],
    ticks: &[u64],
    events: &[TimelineEvent],
    cancellation: &ParseCancellation,
) -> DemoResult<ProjectileEvidence> {
    let (samples, flames, smoke) =
        collect_samples(bytes, ticks, cancellation, REPLAY_MAX_EFFECT_RECORDS)?;
    Ok(ProjectileEvidence {
        flights: materialize(samples, events)?,
        flames,
        smoke,
    })
}

fn collect_samples(
    bytes: &[u8],
    ticks: &[u64],
    cancellation: &ParseCancellation,
    maximum_rows: usize,
) -> DemoResult<(Vec<Sample>, InfernoFlames, SmokeEvidence)> {
    // demoparser strips the entity class from weapon and grenade fields.
    const ROTATION: &str = "CBodyComponentBaseAnimGraph.m_angRotation";
    cancellation.check()?;
    let huffman = create_huffman_lookup_table();
    let inputs = ParserInputs {
        real_name_to_og_name: AHashMap::default(),
        wanted_player_props: Vec::new(),
        wanted_players: Vec::new(),
        wanted_ticks: ticks
            .iter()
            .map(|tick| {
                i32::try_from(*tick).map_err(|_| {
                    DemoError::Parse("projectile tick exceeds parser range".to_owned())
                })
            })
            .collect::<DemoResult<_>>()?,
        wanted_other_props: vec![ROTATION.to_owned()],
        wanted_prop_states: AHashMap::default(),
        wanted_events: ["inferno_startburn", "inferno_expire"]
            .map(str::to_owned)
            .to_vec(),
        parse_ents: true,
        parse_projectiles: true,
        parse_grenades: true,
        parse_weapons: false,
        vector_props_as_lists: false,
        only_header: true,
        only_convars: false,
        huffman_lookup_table: &huffman,
        order_by_steamid: false,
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
    let Some(VarVec::I32(observed_ticks)) = output
        .df
        .get(&TICK_ID)
        .and_then(|column| column.data.as_ref())
    else {
        return Ok((Vec::new(), InfernoFlames::new(), SmokeEvidence::default()));
    };
    let requested = ticks.iter().copied().collect::<HashSet<_>>();
    let mut samples = Vec::new();
    let mut flames = InfernoFlames::new();
    let mut smoke = SmokeEvidence::default();
    let mut journals = HashMap::<EntitySerial, Vec<SmokeJournalUpdate>>::new();
    for update in output.smoke_updates {
        if let Ok(entity) = u64::try_from(update.entity) {
            journals
                .entry(EntitySerial {
                    entity,
                    serial: u64::from(update.serial),
                })
                .or_default()
                .push(update);
        }
    }
    let vectors = |id| {
        output.df.get(&id).and_then(|column| match &column.data {
            Some(VarVec::XYZVec(values)) => Some(values),
            _ => None,
        })
    };
    let colors = vectors(SMOKE_COLOR);
    let rotations = output
        .prop_controller
        .prop_infos
        .iter()
        .find(|info| info.prop_name == ROTATION)
        .and_then(|info| vectors(info.id));
    let incendiaries = output
        .df
        .get(&GRENADE_INCENDIARY)
        .and_then(|column| match &column.data {
            Some(VarVec::Bool(values)) => Some(values),
            _ => None,
        });
    let mut smoke_rows = BTreeMap::<EntitySerial, Vec<usize>>::new();
    for index in 0..observed_ticks.len() {
        let Some(tick) =
            unsigned_at(output.df.get(&TICK_ID), index).filter(|tick| requested.contains(tick))
        else {
            continue;
        };
        let Some(class) = string_at(output.df.get(&GRENADE_TYPE_ID), index)
            .filter(|class| class.contains("Projectile") || *class == "CInferno")
        else {
            continue;
        };
        let entity = unsigned_at(output.df.get(&ENTITY_ID_ID), index)
            .ok_or_else(|| DemoError::Parse("projectile entity id is absent".to_owned()))?;
        let position = [
            finite_at(output.df.get(&GRENADE_X), index)?,
            finite_at(output.df.get(&GRENADE_Y), index)?,
            finite_at(output.df.get(&GRENADE_Z), index)?,
        ];
        if position.iter().any(|value| value.abs() > 1_000_000.0) {
            return Err(DemoError::Parse(
                "projectile coordinate is outside world bounds".to_owned(),
            ));
        }
        let serial = unsigned_at(output.df.get(&GRENADE_SERIAL_ID), index)
            .ok_or_else(|| DemoError::Parse("projectile entity serial is absent".to_owned()))?;
        let incendiary = incendiaries
            .and_then(|values| values.get(index))
            .copied()
            .flatten();
        if class == "CInferno" {
            let burning = flames
                .entry(TickEntity { tick, entity })
                .or_insert_with(|| InfernoSample {
                    serial,
                    incendiary,
                    start_tick: None,
                    positions: Vec::new(),
                });
            if burning.serial != serial {
                return Err(DemoError::Parse(
                    "conflicting inferno entity serials".to_owned(),
                ));
            }
            if burning.positions.len() == REPLAY_MAX_FLAMES {
                return Err(DemoError::Parse(
                    "inferno exceeds its networked flame count".to_owned(),
                ));
            }
            burning.positions.push(position);
            continue;
        }
        let owner = unsigned_at(output.df.get(&STEAMID_ID), index)
            .filter(|id| *id != 0)
            .map(|id| id.to_string());
        if let Some(color) = colors
            .and_then(|values| values.get(index))
            .copied()
            .flatten()
            .and_then(smoke_rgb)
        {
            smoke.colors.insert(TickEntity { tick, entity }, color);
        }
        if class == "CSmokeGrenadeProjectile" {
            smoke_rows
                .entry(EntitySerial { entity, serial })
                .or_default()
                .push(samples.len());
        }
        samples.push(Sample {
            tick,
            entity,
            serial,
            owner,
            kind: projectile_kind(class, incendiary).to_owned(),
            position,
            angles: rotations
                .and_then(|values| values.get(index))
                .copied()
                .flatten()
                .filter(|angles| angles.iter().all(|axis| axis.abs() <= 180.0)),
        });
    }
    // Each lifetime has an ordered journal and independent state. Reuse the
    // parser's pool so only one solver per worker can be live at a time.
    let smoke_rows: Vec<_> = smoke_rows
        .into_iter()
        .filter_map(|(key, indices)| {
            journals
                .remove(&key)
                .map(|updates| (key.entity, indices, updates))
        })
        .collect();
    apply_native_inferno_boundaries(&mut flames, &output.game_events);
    let decoded = parser.run_on_pool(|| {
        smoke_rows
            .into_par_iter()
            .map(|(entity, rows, updates)| {
                decode_smoke_lifetime(rows, updates, &samples, cancellation)
                    .map(|smoke| (entity, smoke))
            })
            .collect::<DemoResult<Vec<_>>>()
    })?;
    let mut flights = vec![true; samples.len()];
    for (entity, lifetime) in decoded {
        for index in lifetime.effects {
            flights[index] = false;
        }
        if !lifetime.volumes.is_empty() {
            smoke
                .volumes
                .entry(entity)
                .or_default()
                .extend(lifetime.volumes);
        }
    }
    let mut samples: Vec<_> = samples
        .into_iter()
        .zip(flights)
        .filter_map(|(sample, flight)| flight.then_some(sample))
        .collect();
    samples.sort_unstable_by_key(|sample| (sample.entity, sample.serial, sample.tick));
    Ok((samples, flames, smoke))
}

#[cfg(test)]
mod tests;
