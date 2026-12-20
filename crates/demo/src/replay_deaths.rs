//! Death evidence must be read after the entity deltas in the killing packet.
//! Legacy game-event callbacks can still see an alive pawn and its last life's
//! ragdoll fields when the event precedes those deltas.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use demoparser::first_pass::frameparser::FrameParser;
use source2_demo::prelude::{
    Context, DemoRunner, Entity, FieldValue, Interests, Observer, ObserverResult, Parser,
    ParserError,
};
use vibe_cs_domain::{ReplayDeathEvent, ReplayDroppedWeapon, ReplayRagdoll};

use crate::{
    DemoError, DemoResult, ParseCancellation,
    demoparser_backend::parser_decode_error,
    entity_fields::{exact_handle, pawn_position, unsigned, vector3},
};

mod drops;

pub(crate) fn attach(
    bytes: &[u8],
    deaths: &mut [ReplayDeathEvent],
    snapshots: &mut [crate::replay_snapshots::PlayerSnapshot],
    round_starts: BTreeSet<u32>,
    tick_rate: f64,
    cancellation: &ParseCancellation,
) -> DemoResult<()> {
    if deaths.is_empty() && snapshots.is_empty() {
        return Ok(());
    }
    // Source 2 decoding can exceed the Windows blocking pool's default stack
    // on a full match. The input stays borrowed for this bounded parser pass.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("replay-actor-packets".to_owned())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, || {
                capture_packets(
                    bytes,
                    deaths,
                    snapshots,
                    round_starts,
                    tick_rate,
                    cancellation,
                )
            })
            .map_err(|error| DemoError::Join(error.to_string()))?
            .join()
            .map_err(|_| DemoError::ParserPanicked)?
    })
}

fn capture_packets(
    bytes: &[u8],
    deaths: &mut [ReplayDeathEvent],
    snapshots: &mut [crate::replay_snapshots::PlayerSnapshot],
    round_starts: BTreeSet<u32>,
    tick_rate: f64,
    cancellation: &ParseCancellation,
) -> DemoResult<()> {
    let last = deaths
        .last()
        .map_or(0, |v| v.tick)
        .max(snapshots.last().map_or(0, |p| p.tick));
    let end = u32::try_from(last)
        .map_err(|_| DemoError::Parse("actor tick exceeds Source range".to_owned()))?;
    let packets = FrameParser::packet_ticks(bytes, 2_000_000).map_err(parser_decode_error)?;
    let mut schedule: BTreeMap<u32, Vec<Observation>> = BTreeMap::new();
    let mut records = Vec::with_capacity(deaths.len());
    for (index, event) in deaths.iter().enumerate() {
        let tick = u32::try_from(event.tick).expect("sorted death ticks");
        let prior = packets.partition_point(|packet| i64::from(*packet) < i64::from(tick));
        let mut previous = packets[..prior]
            .iter()
            .rev()
            .copied()
            .take_while(|&packet| i64::from(tick) - i64::from(packet) <= 16)
            .filter_map(|packet| u32::try_from(packet).ok());
        let before = previous.next();
        let earlier = before.and_then(|before| previous.find(|&packet| packet < before));
        for (slot, observed) in [before, earlier].into_iter().enumerate() {
            if let Some(observed) = observed {
                schedule
                    .entry(observed)
                    .or_default()
                    .push(Observation::Before(index, slot));
            }
        }
        schedule
            .entry(tick)
            .or_default()
            .push(Observation::Death(index));
        records.push(DeathRecord {
            victim: event
                .victim_player_id
                .parse()
                .expect("canonical replay Steam identity"),
            attacker: event
                .attacker_player_id
                .as_ref()
                .map(|id| id.parse().expect("canonical replay Steam identity")),
            previous: [None, None],
            ragdoll: None,
            dropped_weapons: Vec::new(),
        });
    }
    let parser_error = |error: ParserError| DemoError::Parse(error.to_string());
    let mut parser = Parser::new(bytes).map_err(parser_error)?;
    parser.add_observer(crate::replay_snapshots::view::ViewCapture::new(
        snapshots, tick_rate,
    ));
    let observer = parser.add_observer(DeathCapture {
        cancellation: cancellation.clone(),
        tick_rate,
        schedule,
        records,
        drops: drops::Capture::new(round_starts, end),
    });
    // run_to_tick may stop at the first command of its target tick. Advancing
    // one tick lets TICK_END see every command of the final killing packet.
    let parsed = parser.run_to_tick(end.saturating_add(1));
    cancellation.check()?;
    parsed.map_err(parser_error)?;
    for (event, record) in deaths.iter_mut().zip(&mut observer.borrow_mut().records) {
        event.ragdoll = record.ragdoll.take();
        event.dropped_weapons = std::mem::take(&mut record.dropped_weapons);
    }
    Ok(())
}

enum Observation {
    Before(usize, usize),
    Death(usize),
}

struct PawnSample {
    tick: u32,
    handle: u32,
    position: [f32; 3],
    velocity: Option<[f32; 3]>,
    weapons: Vec<drops::HeldWeapon>,
}

struct DeathRecord {
    victim: u64,
    attacker: Option<u64>,
    previous: [Option<PawnSample>; 2],
    ragdoll: Option<ReplayRagdoll>,
    dropped_weapons: Vec<ReplayDroppedWeapon>,
}

struct DeathCapture {
    cancellation: ParseCancellation,
    tick_rate: f64,
    schedule: BTreeMap<u32, Vec<Observation>>,
    records: Vec<DeathRecord>,
    drops: drops::Capture,
}

impl Observer for DeathCapture {
    fn interests(&self) -> Interests {
        Interests::ENTITY_STATE | Interests::TICK_END
    }

    fn on_tick_end(&mut self, context: &Context) -> ObserverResult {
        self.cancellation.check()?;
        let tick = context.tick();
        self.drops.advance(context, &mut self.records)?;
        let Some(observations) = self.schedule.remove(&tick) else {
            return Ok(());
        };
        let mut pawns = HashMap::new();
        let mut ragdolls = HashMap::new();
        for entity in context.entities().iter() {
            match entity.class().name() {
                "CCSPlayerController" => {
                    if let Some((steam, pawn)) = controller_pawn(context, entity) {
                        pawns.insert(steam, pawn);
                    }
                }
                "CCSRagdoll" => {
                    if let Some(handle) = property(entity, "m_hPlayer").and_then(unsigned)
                        && let Ok(handle) = u32::try_from(handle)
                    {
                        ragdolls.insert(handle, entity);
                    }
                }
                _ => (),
            }
        }
        for observation in observations {
            match observation {
                Observation::Before(index, slot) => {
                    let record = &mut self.records[index];
                    if let Some(&pawn) = pawns.get(&record.victim)
                        && property(pawn, "m_lifeState").and_then(unsigned) == Some(0)
                        && let Some(position) = world_position(pawn)
                    {
                        record.previous[slot] = Some(PawnSample {
                            tick,
                            handle: pawn.handle(),
                            position,
                            velocity: pawn_velocity(pawn),
                            weapons: drops::inventory(context, pawn),
                        });
                    }
                }
                Observation::Death(index) => {
                    let record = &mut self.records[index];
                    if let Some(&victim) = pawns.get(&record.victim) {
                        self.drops
                            .release(context, index, record, victim.handle())?;
                        let attacker = record.attacker.and_then(|steam| pawns.get(&steam).copied());
                        record.ragdoll = death_evidence(
                            victim,
                            attacker,
                            ragdolls.get(&victim.handle()).copied(),
                            &record.previous,
                            self.tick_rate,
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

fn controller_pawn<'a>(context: &'a Context, controller: &Entity) -> Option<(u64, &'a Entity)> {
    let steam = unsigned(property(controller, "m_steamID")?)?;
    let handle = u32::try_from(unsigned(property(controller, "m_hPlayerPawn")?)?).ok()?;
    let pawn = exact_handle(context, handle)?;
    (steam != 0 && pawn.class().name() == "CCSPlayerPawn").then_some((steam, pawn))
}

fn property<'a>(entity: &'a Entity, name: &str) -> Option<&'a FieldValue> {
    entity.get_property(name).ok()
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Source cell positions are bounded world coordinates"
)]
fn world_position(pawn: &Entity) -> Option<[f32; 3]> {
    Some(pawn_position(&pawn.fields())?.map(|axis| axis as f32))
}

fn finite_vector(entity: &Entity, name: &str) -> Option<[f32; 3]> {
    vector3(property(entity, name)?).filter(|vector| vector.iter().all(|axis| axis.is_finite()))
}

fn number(entity: &Entity, name: &str) -> Option<f32> {
    match property(entity, name)? {
        FieldValue::Float(value) if value.is_finite() => Some(*value),
        _ => None,
    }
}

fn integer(entity: &Entity, name: &str) -> Option<i16> {
    let value = property(entity, name)?;
    match value {
        FieldValue::Signed32(value) => i16::try_from(*value).ok(),
        _ => i16::try_from(unsigned(value)?).ok(),
    }
}

fn pawn_velocity(pawn: &Entity) -> Option<[f32; 3]> {
    finite_vector(pawn, "m_vecVelocity").or_else(|| {
        Some([
            number(pawn, "m_vecVelocity.m_vecX")?,
            number(pawn, "m_vecVelocity.m_vecY")?,
            number(pawn, "m_vecVelocity.m_vecZ")?,
        ])
    })
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Source velocity is represented as f32"
)]
fn prior_velocity(
    handle: u32,
    [before, earlier]: &[Option<PawnSample>; 2],
    tick_rate: f64,
) -> Option<[f32; 3]> {
    let before = before.as_ref().filter(|pawn| pawn.handle == handle)?;
    before.velocity.or_else(|| {
        let earlier = earlier.as_ref().filter(|pawn| pawn.handle == handle)?;
        let scale = tick_rate / f64::from(before.tick - earlier.tick);
        Some(std::array::from_fn(|axis| {
            ((f64::from(before.position[axis]) - f64::from(earlier.position[axis])) * scale) as f32
        }))
    })
}

fn shot_direction(attacker: [f32; 3], victim: [f32; 3]) -> Option<[f32; 3]> {
    let delta: [f32; 3] = std::array::from_fn(|axis| victim[axis] - attacker[axis]);
    let length = delta.iter().map(|axis| axis * axis).sum::<f32>().sqrt();
    (length > 0.0).then(|| delta.map(|axis| axis / length))
}

fn death_evidence(
    victim: &Entity,
    attacker: Option<&Entity>,
    ragdoll: Option<&Entity>,
    previous: &[Option<PawnSample>; 2],
    tick_rate: f64,
) -> Option<ReplayRagdoll> {
    let victim_position = world_position(victim)?;
    let attacker_position = attacker.and_then(world_position);
    let recorded = |name| ragdoll.and_then(|entity| finite_vector(entity, name));
    let recorded_int = |name| ragdoll.and_then(|entity| integer(entity, name));
    let dead_pawn =
        (property(victim, "m_lifeState").and_then(unsigned) != Some(0)).then_some(victim);
    let pawn_vector = |name| dead_pawn.and_then(|pawn| finite_vector(pawn, name));
    let nonzero_pawn_vector =
        |name| pawn_vector(name).filter(|vector| vector.iter().any(|&component| component != 0.0));
    let native_force =
        recorded("m_vecForce").or_else(|| nonzero_pawn_vector("m_vRagdollDamageForce"));
    let direction = attacker_position
        .filter(|_| native_force.is_none())
        .and_then(|attacker| shot_direction(attacker, victim_position));
    Some(ReplayRagdoll {
        victim_position,
        attacker_position,
        ragdoll_origin: recorded("m_vecRagdollOrigin")
            .or_else(|| recorded("m_vecOrigin"))
            .or_else(|| nonzero_pawn_vector("m_vRagdollServerOrigin")),
        ragdoll_velocity: recorded("m_vecRagdollVelocity")
            .or_else(|| prior_velocity(victim.handle(), previous, tick_rate)),
        ragdoll_force: native_force.or(direction),
        force_is_direction: direction.is_some(),
        impact_position: nonzero_pawn_vector("m_vRagdollDamagePosition"),
        force_bone: recorded_int("m_nForceBone")
            .or_else(|| recorded_int("m_vecForceBone"))
            .or_else(|| dead_pawn.and_then(|pawn| integer(pawn, "m_nRagdollDamageBone"))),
        death_yaw: ragdoll
            .and_then(|entity| number(entity, "m_flDeathYaw"))
            .or_else(|| pawn_vector("m_qDeathEyeAngles").map(|angles| angles[1])),
        death_pose: recorded_int("m_iDeathPose"),
        death_frame: recorded_int("m_iDeathFrame"),
    })
}
