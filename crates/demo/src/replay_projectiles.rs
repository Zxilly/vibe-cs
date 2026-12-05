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
    second_pass::{
        game_events::GameEvent,
        parser_settings::create_huffman_lookup_table,
        variants::{VarVec, Variant},
    },
};
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use vibe_cs_domain::{
    EventKind, REPLAY_MAX_EFFECT_RECORDS, REPLAY_MAX_FLAMES, ReplayProjectile,
    ReplayProjectilePhase, ReplaySmokeKeyframe, TimelineEvent,
};

use crate::{
    DemoError, DemoResult, ParseCancellation,
    demoparser_backend::{parser_decode_error, parser_resource_policy_error},
    replay_snapshots::{finite_at, string_at, unsigned_at},
    smoke_voxels::SmokeJournal,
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
}

#[derive(Debug)]
pub(crate) struct InfernoSample {
    pub incendiary: Option<bool>,
    pub serial: u64,
    pub start_tick: Option<u64>,
    pub positions: Vec<[f64; 3]>,
}

/// Burning `CInferno` samples keyed by (tick, entity index).
pub(crate) type InfernoFlames = BTreeMap<(u64, u64), InfernoSample>;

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
    /// Native colors keyed by (sample tick, active smoke entity index).
    pub colors: HashMap<(u64, u64), [u8; 3]>,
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
        wanted_other_props: Vec::new(),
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
    let mut journals = HashMap::<(u64, u64), Vec<SmokeJournalUpdate>>::new();
    for update in output.smoke_updates {
        if let Ok(id) = u64::try_from(update.entity) {
            journals
                .entry((id, u64::from(update.serial)))
                .or_default()
                .push(update);
        }
    }
    let colors = output
        .df
        .get(&SMOKE_COLOR)
        .and_then(|column| match &column.data {
            Some(VarVec::XYZVec(values)) => Some(values),
            _ => None,
        });
    let incendiaries = output
        .df
        .get(&GRENADE_INCENDIARY)
        .and_then(|column| match &column.data {
            Some(VarVec::Bool(values)) => Some(values),
            _ => None,
        });
    let mut smoke_rows = BTreeMap::<(u64, u64), Vec<usize>>::new();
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
                .entry((tick, entity))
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
            smoke.colors.insert((tick, entity), color);
        }
        if class == "CSmokeGrenadeProjectile" {
            smoke_rows
                .entry((entity, serial))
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
        });
    }
    // Each lifetime has an ordered journal and independent state. Reuse the
    // parser's pool so only one solver per worker can be live at a time.
    let smoke_rows: Vec<_> = smoke_rows
        .into_iter()
        .filter_map(|(key, indices)| {
            journals
                .remove(&key)
                .map(|updates| (key.0, indices, updates))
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

#[derive(Default)]
struct InfernoBoundary {
    start: bool,
    expire: bool,
}

/// Native expiry also bounds samples outside the analyzed round's events.
/// Simultaneous expiry and reuse drop the ambiguous tick, retaining the new
/// ignition for later samples.
fn apply_native_inferno_boundaries(samples: &mut InfernoFlames, events: &[GameEvent]) {
    let mut boundaries = BTreeMap::<(u64, u64), InfernoBoundary>::new();
    for event in events {
        let starts = match event.name.as_str() {
            "inferno_startburn" => true,
            "inferno_expire" => false,
            _ => continue,
        };
        let entity = event
            .fields
            .iter()
            .find(|field| field.name == "entityid")
            .and_then(|field| match field.data {
                Some(Variant::I32(entity)) => u64::try_from(entity).ok(),
                Some(Variant::U32(entity)) => Some(u64::from(entity)),
                _ => None,
            });
        if let (Some(entity), Ok(tick)) = (entity, u64::try_from(event.tick)) {
            let boundary = boundaries.entry((entity, tick)).or_default();
            if starts {
                boundary.start = true;
            } else {
                boundary.expire = true;
            }
        }
    }
    samples.retain(|&(tick, entity), sample| {
        let Some((&(_, boundary_tick), boundary)) =
            boundaries.range((entity, 0)..=(entity, tick)).next_back()
        else {
            return true;
        };
        if boundary.start && !(boundary.expire && boundary_tick == tick) {
            sample.start_tick = Some(boundary_tick);
            true
        } else {
            false
        }
    });
}

fn decode_smoke_lifetime(
    mut rows: Vec<usize>,
    mut updates: Vec<SmokeJournalUpdate>,
    samples: &[Sample],
    cancellation: &ParseCancellation,
) -> DemoResult<DecodedSmoke> {
    cancellation.check()?;
    rows.sort_unstable_by_key(|&i| samples[i].tick);
    updates.sort_by_key(|update| update.tick);
    let first = &samples[rows[0]];
    let last_tick = samples[*rows.last().unwrap()].tick;
    let mut lifetime = DecodedSmoke::default();
    let mut decoder = None;
    let mut segments: Vec<(u64, [f32; 3], Option<Vec<ReplaySmokeKeyframe>>)> = Vec::new();
    for update in updates {
        let Ok(tick) = u64::try_from(update.tick) else {
            continue;
        };
        if tick > last_tick {
            break;
        }
        let origin = update.origin;
        if !origin
            .iter()
            .all(|c| c.is_finite() && c.abs() <= 1_000_000.0)
        {
            continue;
        }
        let same_origin = segments
            .last()
            .is_some_and(|(_, prev, _)| prev.map(f32::to_bits) == origin.map(f32::to_bits));
        if !same_origin {
            decoder = None;
        }
        if decoder.is_none() && update.offset == 0 {
            decoder = Some(SmokeJournal::new(origin));
        }
        let mut result = decoder
            .as_mut()
            .map(|journal| journal.update(update.offset, &update.bytes));
        // A complete checkpoint may replace an earlier history at the same
        // origin. Keep the new history independent when seeking across it.
        let replacement = update.offset == 0 && matches!(result, Some(Err(_)));
        if replacement {
            let mut fresh = SmokeJournal::new(origin);
            result = Some(fresh.update(0, &update.bytes));
            decoder = Some(fresh);
        }
        match result {
            Some(Ok(Some(cells))) => {
                let key = ReplaySmokeKeyframe {
                    tick,
                    server_tick: update.server_tick,
                    cells,
                };
                if same_origin
                    && !replacement
                    && let Some((_, _, Some(keys))) = segments.last_mut()
                {
                    if keys.last().is_some_and(|k| k.tick == tick) {
                        keys.pop();
                    }
                    keys.push(key);
                } else {
                    segments.push((tick, origin, Some(vec![key])));
                }
            }
            Some(Ok(None)) => {}
            _ => {
                decoder = None;
                if !same_origin || segments.last().is_some_and(|s| s.2.is_some()) {
                    segments.push((tick, origin, None));
                }
            }
        }
    }
    if let Some((first_smoke, _, _)) = segments.first() {
        lifetime.effects.extend(
            rows.into_iter()
                .filter(|&i| samples[i].tick >= *first_smoke),
        );
    }
    let mut end = last_tick;
    for (start, origin, keys) in segments.into_iter().rev() {
        lifetime
            .volumes
            .entry(start)
            .or_insert_with(|| SmokeVolume {
                origin: origin.map(f64::from),
                field: keys.map(Arc::from),
                serial: first.serial,
                owner: first.owner.clone(),
                observed_until: end,
            });
        end = start.saturating_sub(1);
    }
    Ok(lifetime)
}

fn projectile_kind(class: &str, incendiary: Option<bool>) -> &'static str {
    if class.contains("Smoke") {
        "smoke"
    } else if class.contains("Flash") {
        "flash"
    } else if class.contains("HEGrenade") {
        "he"
    } else if class.contains("Incendiary") || incendiary == Some(true) {
        "incendiary"
    } else if class.contains("Molotov") {
        "molotov"
    } else if class.contains("Decoy") {
        "decoy"
    } else {
        "grenade"
    }
}

fn materialize(
    samples: Vec<Sample>,
    events: &[TimelineEvent],
) -> DemoResult<BTreeMap<u64, Vec<ReplayProjectile>>> {
    let mut detonations = HashMap::<u64, Vec<u64>>::new();
    for event in events {
        if (event.id.starts_with("smokegrenade_detonate-")
            || event.id.starts_with("flashbang_detonate-")
            || event.id.starts_with("hegrenade_detonate-")
            || event.id.starts_with("decoy_started-"))
            && let Some(entity) = event
                .detail
                .get("entityid")
                .and_then(serde_json::Value::as_u64)
        {
            detonations.entry(entity).or_default().push(event.tick);
        }
    }
    let mut lifetimes = HashMap::<(u64, u64), (u64, u64)>::new();
    let mut unique = HashSet::new();
    for sample in &samples {
        if !unique.insert((sample.entity, sample.serial, sample.tick)) {
            return Err(DemoError::Parse("duplicate projectile snapshot".to_owned()));
        }
        let entry = lifetimes
            .entry((sample.entity, sample.serial))
            .or_insert((sample.tick, sample.tick));
        entry.0 = entry.0.min(sample.tick);
        entry.1 = entry.1.max(sample.tick);
    }
    for ((entity, _), (start, end)) in &mut lifetimes {
        if let Some(tick) = detonations.get(entity).and_then(|ticks| {
            ticks
                .iter()
                .filter(|tick| **tick >= *start && **tick <= *end)
                .min()
        }) {
            *end = tick.saturating_sub(1);
        }
    }
    let mut frames = BTreeMap::<u64, Vec<ReplayProjectile>>::new();
    for sample in samples {
        let (start_tick, end_tick) = lifetimes[&(sample.entity, sample.serial)];
        if sample.tick > end_tick {
            continue;
        }
        frames
            .entry(sample.tick)
            .or_default()
            .push(ReplayProjectile {
                id: format!("projectile:{}:{}", sample.entity, sample.serial),
                owner_id: sample.owner,
                kind: sample.kind,
                phase: ReplayProjectilePhase::Flying,
                start_tick,
                end_tick,
                position: sample.position,
                active: true,
                radius: None,
                masks_vision: false,
                flames: Vec::new(),
                smoke_field: None,
                smoke_color: None,
            });
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(tick: u64, serial: u64) -> Sample {
        Sample {
            tick,
            entity: 42,
            serial,
            owner: Some("76561198000000000".to_owned()),
            kind: "smoke".to_owned(),
            position: [0.0; 3],
        }
    }

    #[test]
    fn native_inferno_expiry_bounds_even_round_trimmed_samples() {
        use demoparser::second_pass::game_events::EventField;

        let event = |name: &str, tick| GameEvent {
            name: name.to_owned(),
            fields: vec![EventField {
                name: "entityid".to_owned(),
                data: Some(Variant::I32(352)),
            }],
            tick,
        };
        let mut samples: InfernoFlames = [
            (23, 352),
            (24, 352),
            (25, 352),
            (26, 353),
            (37, 352),
            (38, 352),
        ]
        .into_iter()
        .map(|key| {
            (
                key,
                InfernoSample {
                    serial: 42,
                    incendiary: None,
                    start_tick: None,
                    positions: vec![[0.0; 3]],
                },
            )
        })
        .collect();
        apply_native_inferno_boundaries(
            &mut samples,
            &[
                event("inferno_expire", 24),
                event("inferno_startburn", 24),
                event("inferno_startburn", 10),
                event("inferno_expire", 30),
                event("inferno_startburn", 38),
            ],
        );
        assert_eq!(
            samples.keys().copied().collect::<Vec<_>>(),
            [(23, 352), (25, 352), (26, 353), (38, 352)]
        );
        assert_eq!(samples[&(23, 352)].start_tick, Some(10));
        assert_eq!(samples[&(25, 352)].start_tick, Some(24));
        assert_eq!(samples[&(26, 353)].start_tick, None);
        assert_eq!(samples[&(38, 352)].start_tick, Some(38));
    }

    #[test]
    fn reused_entity_slots_remain_distinct_trajectories() {
        let frames = materialize(
            vec![sample(8, 1), sample(16, 1), sample(24, 2), sample(32, 2)],
            &[],
        )
        .unwrap();
        assert_eq!(frames[&8][0].id, frames[&16][0].id);
        assert_ne!(frames[&16][0].id, frames[&24][0].id);
        assert_eq!(
            (frames[&24][0].start_tick, frames[&24][0].end_tick),
            (24, 32)
        );
        assert!(materialize(vec![sample(8, 1), sample(8, 1)], &[]).is_err());
    }

    #[test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR"]
    fn real_mirage_samples_preserve_ground_fire_identity() {
        let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
        let bytes = std::fs::read(root.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
        let ticks = [82_400, 82_712, 82_755];
        let (_, flames, _) =
            collect_samples(&bytes, &ticks, &ParseCancellation::default(), 100_000).unwrap();
        // The corresponding grenade_thrown events identify TeSeS's incendiary at 82063
        // and FalleN's Molotov at 82238. Both ground effects coexist at tick 82400.
        assert_eq!(flames[&(82_400, 333)].incendiary, Some(true));
        for tick in ticks {
            assert_eq!(flames[&(tick, 201)].incendiary, Some(false));
        }
    }

    #[test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR"]
    fn real_projectile_collection_obeys_the_shared_zero_row_budget() {
        let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
        let bytes = std::fs::read(root.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
        let error = collect_samples(&bytes, &[50_000, 60_000], &ParseCancellation::default(), 0)
            .unwrap_err();
        assert!(
            matches!(error, DemoError::ParserResourceLimit { .. }),
            "{error}"
        );
    }
}
