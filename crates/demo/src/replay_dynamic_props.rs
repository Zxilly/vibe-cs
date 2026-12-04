//! Reconcile packet entity generations into map placements with sparse state.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use demoparser::second_pass::{game_events::GameEvent, variants::Variant};
use vibe_cs_domain::{
    REPLAY_MAX_DYNAMIC_PROPS, ReplayDynamicProp, ReplayDynamicPropKind, ReplayDynamicPropState,
};

use crate::{
    DemoError, DemoResult,
    replay_combat::{event_field, event_unsigned},
};

const MAX_DOOR_UPDATE_GAP: u32 = 4;

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
struct Spawn {
    kind: ReplayDynamicPropKind,
    origin: [u32; 3],
    model: Option<u64>,
}

type Handle = (u32, u32); // Entity slot and wire serial.

struct Track {
    prop: ReplayDynamicProp,
    handle: Handle,
    qualified: bool,
    health: Option<i32>,
    life: Option<u32>,
    is_brush: bool,
    door_hold_tick: Option<u32>,
}

#[derive(Default)]
struct Tracks {
    spawns: HashMap<Spawn, usize>,
    handles: HashMap<Handle, usize>,
    entries: Vec<Track>,
}

fn text<'a>(event: &'a GameEvent, key: &str) -> Option<&'a str> {
    match event_field(event, key)? {
        Variant::String(value) => Some(value),
        _ => None,
    }
}

fn vector(event: &GameEvent, key: &str) -> Option<[f32; 3]> {
    match event_field(event, key)? {
        Variant::VecXYZ(value) if value.iter().all(|value| value.is_finite()) => Some(*value),
        _ => None,
    }
}

fn origin(event: &GameEvent) -> Option<[f32; 3]> {
    if let Some(origin) = vector(event, "m_vecOrigin") {
        return Some(origin);
    }
    let cell = |field| event_unsigned(event, field).map(u64::from);
    let offset = |field| match event_field(event, field)? {
        Variant::F32(value) => Some(f64::from(*value)),
        _ => None,
    };
    let origin = crate::entity_replay::reconstruct_cell_position(
        [cell("m_cellX")?, cell("m_cellY")?, cell("m_cellZ")?],
        [offset("m_vecX")?, offset("m_vecY")?, offset("m_vecZ")?],
    )?;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Source map placement coordinates are single precision"
    )]
    let origin = origin.map(|value| value as f32);
    Some(origin)
}

fn kind(class: &str) -> (ReplayDynamicPropKind, bool) {
    match class {
        "CBasePropDoor" | "CPropDoorRotating" | "CFuncDoorRotating" => {
            (ReplayDynamicPropKind::RotatingDoor, true)
        }
        // General classes also include placed entities that never break.
        // Qualify them when the packet stream records a break or removal.
        "CDynamicProp" | "CFuncBrush" => (ReplayDynamicPropKind::Breakable, false),
        _ => (ReplayDynamicPropKind::Breakable, true),
    }
}

impl Track {
    #[expect(
        clippy::float_cmp,
        reason = "identical decoded angles are redundant keyframes"
    )]
    fn record(&mut self, state: ReplayDynamicPropState) {
        let states = &mut self.prop.states;
        if states.last().is_some_and(|last| last.tick == state.tick) {
            states.pop();
        }
        if states
            .last()
            .is_none_or(|last| last.intact != state.intact || last.angles != state.angles)
        {
            states.push(state);
        }
    }
}

impl Tracks {
    #[expect(
        clippy::float_cmp,
        reason = "an exact repeated network pose anchors the next swing"
    )]
    fn observe(
        &mut self,
        event: &GameEvent,
        tick: u32,
        kills: &HashSet<(u32, u32)>,
        round_start: u32,
    ) -> DemoResult<()> {
        let Some(slot) = event_unsigned(event, "entity_id") else {
            return Ok(());
        };
        let Some(serial) = event_unsigned(event, "serial") else {
            return Ok(());
        };
        if slot >= 1 << 14 || serial >= 1 << 17 {
            return Ok(());
        }
        let Some(operation) = text(event, "operation") else {
            return Ok(());
        };
        let handle = (slot, serial);
        if operation == "deleted" {
            if let Some(index) = self.handles.remove(&handle) {
                let track = &mut self.entries[index];
                if track.handle == handle && track.prop.kind == ReplayDynamicPropKind::Breakable {
                    // A linked brush can be removed by an authored Kill input
                    // without broadcasting entity_killed for the target.
                    track.qualified |= kills.contains(&(tick, slot))
                        || (track.is_brush && track.prop.name.is_some() && tick > round_start);
                    track.record(ReplayDynamicPropState {
                        tick,
                        intact: false,
                        angles: track.prop.spawn_angles,
                        interpolate: false,
                    });
                }
            }
            return Ok(());
        }

        let angles = vector(event, "m_angRotation")
            .filter(|angles| angles.iter().all(|angle| angle.abs() <= 360.0));
        let (index, recreated) = if let Some(index) = self.handles.get(&handle).copied() {
            (index, false)
        } else {
            if operation != "created" {
                return Ok(());
            }
            let Some(origin) = origin(event) else {
                return Ok(());
            };
            let Some(class) = text(event, "class") else {
                return Ok(());
            };
            let (kind, qualified) = kind(class);
            let model = match event_field(event, "m_hModel") {
                Some(Variant::U64(value)) => Some(*value),
                _ => event_unsigned(event, "m_nModelIndex").map(u64::from),
            };
            let spawn = Spawn {
                kind,
                origin: origin.map(f32::to_bits),
                model,
            };
            let next_index = self.entries.len();
            let index = *self.spawns.entry(spawn).or_insert(next_index);
            if index == next_index {
                if next_index >= REPLAY_MAX_DYNAMIC_PROPS {
                    return Err(DemoError::ParserResourceLimit {
                        resource: "replay_dynamic_props".to_owned(),
                        limit: REPLAY_MAX_DYNAMIC_PROPS,
                        actual: next_index + 1,
                    });
                }
                self.entries.push(Track {
                    prop: ReplayDynamicProp {
                        id: (serial << 14) | slot,
                        kind,
                        spawn_origin: origin,
                        spawn_angles: angles.unwrap_or([0.0; 3]),
                        name: text(event, "name").map(str::to_owned),
                        states: Vec::new(),
                    },
                    handle,
                    qualified,
                    health: None,
                    life: None,
                    is_brush: class == "CFuncBrush",
                    door_hold_tick: None,
                });
            }
            self.handles.insert(handle, index);
            (index, true)
        };
        let track = &mut self.entries[index];
        if track.handle != handle && operation != "created" {
            return Ok(());
        }
        if track.handle != handle {
            self.handles.remove(&track.handle);
        }
        track.handle = handle;
        if track.prop.name.is_none() {
            track.prop.name = text(event, "name").map(str::to_owned);
        }
        let last = track.prop.states.last();
        let (intact, angles, interpolate) = match track.prop.kind {
            ReplayDynamicPropKind::Breakable => {
                let health = match event_field(event, "m_iHealth") {
                    Some(Variant::I32(health)) => Some(*health),
                    _ => event_unsigned(event, "m_iHealth")
                        .and_then(|value| i32::try_from(value).ok()),
                };
                let life = event_unsigned(event, "m_lifeState");
                let broke = (track.health.is_some_and(|health| health > 0)
                    && health.is_some_and(|health| health <= 0))
                    || (track.life == Some(0) && life.is_some_and(|life| life != 0));
                let restored = (track.health.is_some_and(|health| health <= 0)
                    && health.is_some_and(|health| health > 0))
                    || (track.life.is_some_and(|life| life != 0) && life == Some(0));
                track.health = health;
                track.life = life;
                track.qualified |= !recreated && broke;
                let intact = if recreated {
                    life.is_none_or(|life| life == 0)
                } else {
                    !broke && (restored || last.is_none_or(|last| last.intact))
                };
                (intact, track.prop.spawn_angles, false)
            }
            ReplayDynamicPropKind::RotatingDoor => {
                let Some(angles) = angles else {
                    return Ok(());
                };
                let previous = track
                    .prop
                    .states
                    .iter()
                    .rev()
                    .find(|state| state.tick < tick)
                    .copied();
                let mut interpolate = false;
                if recreated {
                    track.door_hold_tick = None;
                } else if let Some(previous) = previous {
                    if previous.angles == angles {
                        track.door_hold_tick = Some(tick);
                    } else {
                        // An unchanged packet can anchor the start of the next
                        // swing, even when the last changed keyframe is old.
                        let hold = track
                            .door_hold_tick
                            .filter(|hold| (previous.tick..tick).contains(hold));
                        let from = hold.unwrap_or(previous.tick);
                        interpolate = from >= round_start && tick - from <= MAX_DOOR_UPDATE_GAP;
                        if interpolate && from != previous.tick {
                            let states = &mut track.prop.states;
                            let index = states.partition_point(|state| state.tick < from);
                            states.insert(
                                index,
                                ReplayDynamicPropState {
                                    tick: from,
                                    interpolate: false,
                                    ..previous
                                },
                            );
                        }
                    }
                }
                (true, angles, interpolate)
            }
        };
        track.record(ReplayDynamicPropState {
            tick,
            intact,
            angles,
            interpolate,
        });
        Ok(())
    }
}

/// Select the state at the replay start plus the changes in its tick range.
/// A door swing crossing the range edge keeps its pose at that boundary.
#[expect(
    clippy::float_cmp,
    reason = "an exactly unchanged boundary pose needs no extra keyframe"
)]
fn clip_states(
    states: &[ReplayDynamicPropState],
    start: u32,
    end: u32,
) -> Vec<ReplayDynamicPropState> {
    let sample = |tick: u32, after: usize| {
        let previous = *states.get(after.checked_sub(1)?)?;
        if states.get(after).is_some_and(|state| state.tick == tick) {
            return None;
        }
        let mut sample = ReplayDynamicPropState {
            tick,
            interpolate: false,
            ..previous
        };
        if let Some(next) = states.get(after).filter(|next| next.interpolate) {
            let duration = u16::try_from(next.tick - previous.tick).ok()?;
            let elapsed = u16::try_from(tick - previous.tick).ok()?;
            let fraction = f32::from(elapsed) / f32::from(duration);
            for (axis, value) in sample.angles.iter_mut().enumerate() {
                let delta = (next.angles[axis] - *value + 180.0).rem_euclid(360.0) - 180.0;
                *value = (*value + delta * fraction + 180.0).rem_euclid(360.0) - 180.0;
            }
            sample.interpolate = true;
        }
        Some(sample)
    };
    let first = states.partition_point(|state| state.tick < start);
    let last = states.partition_point(|state| state.tick <= end);
    let mut clipped = Vec::with_capacity(last - first + 2);
    if let Some(baseline) = sample(start, first) {
        clipped.push(ReplayDynamicPropState {
            interpolate: false,
            ..baseline
        });
    }
    clipped.extend_from_slice(&states[first..last]);
    if let Some(edge) = sample(end, last).filter(|state| state.interpolate)
        && clipped
            .last()
            .is_some_and(|previous| previous.tick < end && previous.angles != edge.angles)
    {
        clipped.push(edge);
    }
    if let Some(first) = clipped.first_mut() {
        first.interpolate = false;
    }
    clipped
}

pub(crate) fn collect(
    events: &[GameEvent],
    [start, end]: [u64; 2],
) -> DemoResult<Vec<ReplayDynamicProp>> {
    let (Ok(start), Ok(end)) = (u32::try_from(start), u32::try_from(end)) else {
        return Err(DemoError::Parse(
            "map prop replay range exceeds Source ticks".to_owned(),
        ));
    };
    let mut by_tick = BTreeMap::<u32, Vec<&GameEvent>>::new();
    let mut kills = HashSet::new();
    let mut round_starts = BTreeSet::new();
    for event in events {
        let Ok(tick) = u32::try_from(event.tick) else {
            continue;
        };
        match event.name.as_str() {
            "replay_map_prop" => by_tick.entry(tick).or_default().push(event),
            "entity_killed" => {
                if let Some(slot) = event_unsigned(event, "entindex_killed") {
                    kills.insert((tick, slot));
                }
            }
            "round_start" => {
                round_starts.insert(tick);
            }
            _ => {}
        }
    }
    let mut tracks = Tracks::default();
    for (tick, events) in by_tick {
        if tick > end.saturating_add(MAX_DOOR_UPDATE_GAP) {
            break;
        }
        let round_start = round_starts
            .range(..=tick)
            .next_back()
            .copied()
            .unwrap_or(0);
        for event in events {
            tracks.observe(event, tick, &kills, round_start)?;
        }
    }
    Ok(tracks
        .entries
        .into_iter()
        .filter_map(|mut track| {
            track.prop.states = clip_states(&track.prop.states, start, end);
            (track.qualified && !track.prop.states.is_empty()).then_some(track.prop)
        })
        .collect())
}

#[cfg(test)]
mod audit;

#[cfg(test)]
mod tests {
    use super::*;
    use demoparser::second_pass::game_events::EventField;

    fn event(
        name: &str,
        tick: i32,
        fields: impl IntoIterator<Item = (&'static str, Variant)>,
    ) -> GameEvent {
        GameEvent {
            name: name.to_owned(),
            tick,
            fields: fields
                .into_iter()
                .map(|(name, value)| EventField {
                    name: name.to_owned(),
                    data: Some(value),
                })
                .collect(),
        }
    }

    fn packet(
        tick: i32,
        operation: &str,
        [slot, serial]: [u32; 2],
        class: &str,
        yaw: f32,
    ) -> GameEvent {
        event(
            "replay_map_prop",
            tick,
            [
                ("class", Variant::String(class.to_owned())),
                ("operation", Variant::String(operation.to_owned())),
                ("entity_id", Variant::U32(slot)),
                ("serial", Variant::U32(serial)),
                ("m_vecOrigin", Variant::VecXYZ([10.0, 20.0, -30.0])),
                ("m_angRotation", Variant::VecXYZ([0.0, yaw, 0.0])),
            ],
        )
    }

    fn state_ticks(prop: &ReplayDynamicProp) -> Vec<(u32, bool)> {
        prop.states
            .iter()
            .map(|state| (state.tick, state.intact))
            .collect()
    }

    #[test]
    fn breakable_rejoins_a_new_slot_and_serial_and_seeds_a_selected_range() {
        let class = "CBreakable";
        let packets = [
            packet(1, "created", [19, 2], class, 30.0),
            packet(10, "deleted", [19, 2], class, 30.0),
            packet(20, "created", [21, 7], class, 30.0),
            packet(20, "deleted", [19, 2], class, 30.0),
            packet(21, "updated", [21, 7], class, 30.0),
        ];
        let props = collect(&packets, [12, 30]).unwrap();
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].id, (2 << 14) | 0x13);
        assert_eq!(state_ticks(&props[0]), [(12, false), (20, true)]);
    }

    #[test]
    fn generic_dynamic_prop_deletion_requires_a_kill_on_the_same_slot_and_tick() {
        let class = "CDynamicProp";
        let mut packets = vec![
            packet(1, "created", [19, 2], class, 30.0),
            packet(10, "deleted", [19, 2], class, 30.0),
        ];
        packets.push(event(
            "entity_killed",
            10,
            [("entindex_killed", Variant::U32(20))],
        ));
        assert_eq!(
            collect(&packets, [1, 12]).unwrap(),
            [] as [ReplayDynamicProp; 0]
        );
        packets.push(event(
            "entity_killed",
            10,
            [("entindex_killed", Variant::U32(19))],
        ));
        let props = collect(&packets, [1, 12]).unwrap();
        assert_eq!(
            props[0]
                .states
                .last()
                .map(|state| (state.tick, state.intact)),
            Some((10, false))
        );
    }

    #[test]
    fn dynamic_prop_health_transition_records_the_break_and_reset_without_deletion() {
        let health = |tick, op, value| {
            let mut event = packet(tick, op, [8, 1], "CDynamicProp", 30.0);
            event.fields.push(EventField {
                name: "m_iHealth".to_owned(),
                data: Some(Variant::I32(value)),
            });
            event
        };
        let packets = [
            health(5, "created", 20),
            health(10, "updated", 10),
            health(12, "updated", 0),
            event("round_start", 18, []),
            health(18, "updated", 20),
        ];
        let props = collect(&packets, [11, 18]).unwrap();
        assert_eq!(props.len(), 1);
        assert_eq!(
            state_ticks(&props[0]),
            [(11, true), (12, false), (18, true)]
        );
    }

    #[test]
    fn linked_brush_uses_its_own_packet_removal_and_round_reset() {
        let glass = |tick, op| packet(tick, op, [8, 1], "CBreakable", 30.0);
        let tint = |tick, op, serial| {
            let mut event = packet(tick, op, [9, serial], "CFuncBrush", 30.0);
            let origin = event
                .fields
                .iter_mut()
                .find(|field| field.name == "m_vecOrigin")
                .unwrap();
            origin.data = Some(Variant::VecXYZ([11.0, 20.0, -30.0]));
            event.fields.push(EventField {
                name: "name".to_owned(),
                data: Some(Variant::String("[PR#]21604_Window_additive".to_owned())),
            });
            event
        };
        let packets = [
            glass(5, "created"),
            tint(5, "created", 2),
            event("round_start", 8, []),
            glass(12, "deleted"),
            tint(13, "deleted", 2),
            event("round_start", 20, []),
            tint(20, "created", 3),
            tint(20, "deleted", 2),
            glass(20, "created"),
        ];
        let props = collect(&packets, [8, 19]).unwrap();
        assert_eq!(props.len(), 2);
        assert_eq!(state_ticks(&props[0]), [(8, true), (12, false)]);
        assert_eq!(state_ticks(&props[1]), [(8, true), (13, false)]);
        let props = collect(&packets, [15, 20]).unwrap();
        assert_eq!(state_ticks(&props[0]), [(15, false), (20, true)]);
        assert_eq!(state_ticks(&props[1]), [(15, false), (20, true)]);
        let props = collect(&packets, [20, 22]).unwrap();
        assert_eq!(state_ticks(&props[0]), [(20, true)]);
        assert_eq!(state_ticks(&props[1]), [(20, true)]);
    }

    #[test]
    fn door_swing_keeps_continuous_packet_angles_and_steps_a_round_reset() {
        let class = "CPropDoorRotating";
        let packets = [
            packet(1, "created", [21, 7], class, 170.0),
            packet(10, "updated", [21, 7], class, 179.0),
            packet(12, "updated", [21, 7], class, -179.0),
            event("round_start", 13, []),
            packet(14, "updated", [21, 7], class, 170.0),
        ];
        let props = collect(&packets, [11, 14]).unwrap();
        assert!(vibe_cs_domain::valid_replay_dynamic_props(&props, 11, 14));
        let states = &props[0].states;
        assert_eq!(
            states
                .iter()
                .map(|state| (state.tick, state.angles[1], state.interpolate))
                .collect::<Vec<_>>(),
            [(11, -180.0, false), (12, -179.0, true), (14, 170.0, false),]
        );
    }

    #[test]
    fn door_swing_keeps_a_stationary_anchor_and_clips_both_edges_across_yaw_wrap() {
        let door = |tick, op, yaw| packet(tick, op, [21, 7], "CPropDoorRotating", yaw);
        let packets = [
            door(1, "created", 174.0),
            door(10, "updated", 174.0),
            door(12, "updated", 178.0),
            door(14, "updated", -178.0),
            door(16, "updated", -174.0),
            door(18, "updated", 174.0),
            event("round_start", 20, []),
            door(20, "updated", 170.0),
        ];
        let poses = |start, end| {
            let props = collect(&packets, [start, end]).unwrap();
            assert!(vibe_cs_domain::valid_replay_dynamic_props(
                &props, start, end
            ));
            props[0]
                .states
                .iter()
                .map(|state| (state.tick, state.angles[1], state.interpolate))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            poses(11, 15),
            [
                (11, 176.0, false),
                (12, 178.0, true),
                (14, -178.0, true),
                (15, -176.0, true)
            ]
        );
        assert_eq!(poses(13, 13), [(13, -180.0, false)]);
        assert_eq!(poses(17, 17), [(17, -180.0, false)]);
        assert_eq!(poses(19, 21), [(19, 174.0, false), (20, 170.0, false)]);
    }
}
