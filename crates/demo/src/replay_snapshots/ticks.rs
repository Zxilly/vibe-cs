use std::{
    collections::{BTreeSet, HashMap},
    io,
};

use demoparser::first_pass::frameparser::FrameParser;
use source2_demo::prelude::{
    Context, DemoRunner, Entity, EntityEvents, FieldValue, GameEvent, Interests, Observer,
    ObserverResult, Parser,
};
use vibe_cs_domain::{REPLAY_VIEW_TICKS, ReplayArtifact, ReplayFrame, ReplayRequest};

use crate::{
    DemoError, DemoResult, ParseCancellation,
    demoparser_backend::parser_decode_error,
    entity_fields::unsigned,
    worker_protocol::{RESPONSE_BYTES, WorkerResponse, write_message},
};

fn packet_ticks(bytes: &[u8]) -> DemoResult<Vec<u64>> {
    Ok(FrameParser::packet_ticks(bytes, 2_000_000)
        .map_err(parser_decode_error)?
        .into_iter()
        .filter_map(|tick| u64::try_from(tick).ok())
        .collect())
}

fn in_range(available: &[u64], start: u64, end: u64) -> &[u64] {
    &available[available.partition_point(|&tick| tick < start)
        ..available.partition_point(|&tick| tick <= end)]
}

fn nearest_packet(available: &[u64], tick: u64) -> DemoResult<u64> {
    let next = available.partition_point(|&candidate| candidate < tick);
    [
        next.checked_sub(1).and_then(|index| available.get(index)),
        available.get(next),
    ]
    .into_iter()
    .flatten()
    .min_by_key(|candidate| candidate.abs_diff(tick))
    .copied()
    .filter(|candidate| candidate.abs_diff(tick) <= 16)
    .ok_or_else(|| DemoError::Unavailable {
        capability: "replay",
        reason: format!("no actual Demo packet within 16 ticks of sample {tick}"),
    })
}

pub(crate) fn select_snapshot_ticks(bytes: &[u8], requested: &[u64]) -> DemoResult<Vec<u64>> {
    let Some((&start, &end)) = requested.first().zip(requested.last()) else {
        return Ok(Vec::new());
    };
    let packets = packet_ticks(bytes)?;
    let available = in_range(&packets, start, end);
    let selected = requested
        .iter()
        .map(|&tick| nearest_packet(available, tick))
        .collect::<DemoResult<BTreeSet<_>>>()?;
    Ok(selected.into_iter().collect())
}

pub(crate) fn select_dense_ticks(
    bytes: &[u8],
    request: &ReplayRequest,
    maximum: usize,
    cancellation: &ParseCancellation,
) -> DemoResult<DenseTicks> {
    let ranges = selection_ranges(request)?;
    let packets = packet_ticks(bytes)?;
    let available = in_range(&packets, ranges[0][0], ranges.last().unwrap()[1]);
    let mut selected = request
        .rounds
        .iter()
        .chain(&request.highlights)
        .flatten()
        .map(|&boundary| nearest_packet(available, boundary))
        .collect::<DemoResult<BTreeSet<_>>>()?;
    let candidates: BTreeSet<_> = ranges
        .into_iter()
        .flat_map(|[start, end]| in_range(available, start, end).iter().copied())
        .collect();
    selected.extend(
        request
            .event_ticks
            .iter()
            .copied()
            .filter(|tick| candidates.contains(tick)),
    );
    if candidates.is_empty() && selected.is_empty() {
        return Err(DemoError::Unavailable {
            capability: "replay",
            reason: "replay ranges contain no Demo packets".to_owned(),
        });
    }
    let mut selection = DenseTicks {
        samples: Vec::new(),
        packets: candidates.union(&selected).copied().collect(),
        required: selected,
        bounces: BTreeSet::new(),
        has_exact_events: false,
    };
    selection.set_maximum(bytes, maximum, cancellation)?;
    Ok(selection)
}

pub(crate) struct DenseTicks {
    pub samples: Vec<u64>,
    packets: Vec<u64>,
    required: BTreeSet<u64>,
    bounces: BTreeSet<u64>,
    has_exact_events: bool,
}

impl DenseTicks {
    pub(crate) fn set_maximum(
        &mut self,
        bytes: &[u8],
        maximum: usize,
        cancellation: &ParseCancellation,
    ) -> DemoResult<()> {
        if self.packets.len() <= maximum {
            self.samples.clone_from(&self.packets);
        } else {
            self.collect_required_ticks(bytes, cancellation)?;
            self.samples = sample_ticks(self.packets.iter().copied(), &self.required, maximum)?;
        }
        Ok(())
    }

    fn collect_required_ticks(
        &mut self,
        bytes: &[u8],
        cancellation: &ParseCancellation,
    ) -> DemoResult<()> {
        // Shots, jumps, pin changes and bounces have no Match Analysis
        // timeline event. Discover them once if the replay drops packets.
        if !self.has_exact_events {
            collect_exact_ticks(
                bytes,
                &self.packets,
                &mut self.required,
                &mut self.bounces,
                cancellation,
            )?;
            self.has_exact_events = true;
        }
        Ok(())
    }

    // Add contact pairs after choosing the normal cadence. Counting them
    // against the optional packet spacing would move unrelated player
    // samples across the entire match every time a grenade bounced.
    pub(crate) fn include_bounces(&mut self, maximum: usize) -> DemoResult<()> {
        if !self.bounces.is_empty() {
            self.samples.extend(&self.bounces);
            self.samples.sort_unstable();
            self.samples.dedup();
            if self.samples.len() > maximum {
                let required = self.required.union(&self.bounces).copied().collect();
                self.samples = sample_ticks(self.packets.iter().copied(), &required, maximum)?;
            }
        }
        Ok(())
    }

    pub(crate) fn fit_worker_response(
        mut self,
        bytes: &[u8],
        replay: &mut ReplayArtifact,
        cancellation: &ParseCancellation,
    ) -> DemoResult<()> {
        // Worker and cache both serialize compact frames. Leave space for the
        // cache document's key, hashes, and generation metadata.
        const MAX_BYTES: u64 = RESPONSE_BYTES - 1024;
        loop {
            cancellation.check()?;
            let mut counter = ByteCount::default();
            write_message(&mut counter, u64::MAX, &WorkerResponse::Success(&*replay)).map_err(
                |error| DemoError::Parse(format!("replay worker serialization: {error}")),
            )?;
            if counter.0 <= MAX_BYTES {
                return Ok(());
            }
            self.collect_required_ticks(bytes, cancellation)?;
            self.required.append(&mut self.bounces);
            let frames = &mut replay.frames;
            self.required.extend(
                frames
                    .iter()
                    .filter(|frame| !frame.weapon_fires.is_empty())
                    .map(|frame| frame.tick),
            );
            self.required
                .extend([replay.fidelity.start_tick, replay.fidelity.end_tick]);
            // The observer codec carries a short, tick-relative curve.
            // Keep its span encodable even if the worker has to thin twice.
            protect_view_intervals(frames, &mut self.required);
            // Some bytes belong to shared tables, so the frame count must
            // shrink faster than the measured byte ratio when near the limit.
            let target =
                usize::try_from(frames.len() as u64 * MAX_BYTES / counter.0).unwrap_or(usize::MAX);
            let maximum = target.min(frames.len() * 19 / 20).max(self.required.len());
            if maximum >= frames.len() {
                return Err(DemoError::ParserResourceLimit {
                    resource: "replay_worker_bytes".to_owned(),
                    limit: usize::try_from(MAX_BYTES).unwrap(),
                    actual: usize::try_from(counter.0).unwrap_or(usize::MAX),
                });
            }
            let candidates = frames.iter().map(|frame| frame.tick);
            let keep =
                evenly_sample_ticks(candidates, &self.required, maximum - self.required.len());
            retain_frames(frames, &keep);
            replay.fidelity.frame_count = frames.len() as u64;
        }
    }
}

fn protect_view_intervals(frames: &[ReplayFrame], required: &mut BTreeSet<u64>) {
    let mut anchor = frames[0].tick;
    for pair in frames.windows(2) {
        let prev = pair[0].tick;
        let next = pair[1].tick;
        if next - anchor > u64::from(REPLAY_VIEW_TICKS) {
            required.insert(prev);
            anchor = prev;
            if next - prev > u64::from(REPLAY_VIEW_TICKS) {
                // Disjoint requested ranges must stay disjoint.
                required.insert(next);
                anchor = next;
            }
        }
        if required.contains(&next) {
            anchor = next;
        }
    }
}

fn retain_frames(frames: &mut Vec<ReplayFrame>, keep: &BTreeSet<u64>) {
    let mut anchor = 0;
    for i in 1..frames.len() {
        if keep.contains(&frames[i].tick) {
            anchor = i;
            continue;
        }
        let (before, tail) = frames.split_at_mut(i);
        let offset =
            u8::try_from(tail[0].tick - before[anchor].tick).expect("bounded view interval");
        for player in &mut before[anchor].players {
            if let Some(sample) = tail[0].players.iter().find(|p| p.id == player.id) {
                super::view::append_sample(player, sample, offset);
            }
        }
    }
    frames.retain(|frame| keep.contains(&frame.tick));
}

#[derive(Default)]
struct ByteCount(u64);

impl io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn collect_exact_ticks(
    bytes: &[u8],
    available: &[u64],
    ticks: &mut BTreeSet<u64>,
    bounces: &mut BTreeSet<u64>,
    cancellation: &ParseCancellation,
) -> DemoResult<()> {
    let end = u32::try_from(*available.last().expect("selected packet")).expect("packet tick");
    // Source 2 packet decoding can exhaust the default Windows worker stack.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("replay-exact-ticks".to_owned())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, || {
                let mut parser =
                    Parser::new(bytes).map_err(|error| DemoError::Parse(error.to_string()))?;
                parser.add_observer(ExactTicks {
                    available,
                    cancellation,
                    ticks,
                    jumps: HashMap::new(),
                    pulled: BTreeSet::new(),
                    bounce_counts: HashMap::new(),
                    bounces,
                });
                let result = parser.run_to_tick(end + 1);
                cancellation.check()?;
                result.map_err(|error| DemoError::Parse(error.to_string()))
            })
            .map_err(|error| DemoError::Join(error.to_string()))?
            .join()
            .map_err(|_| DemoError::ParserPanicked)?
    })
}

fn selection_ranges(request: &ReplayRequest) -> DemoResult<Vec<[u64; 2]>> {
    let mut ranges: Vec<_> = request
        .rounds
        .iter()
        .chain(&request.highlights)
        .copied()
        .collect();
    let end = u64::from(request.verified_total_ticks);
    if ranges
        .iter()
        .any(|&[start, stop]| start > stop || stop > end)
        || request.event_ticks.iter().any(|&tick| tick > end)
    {
        return Err(DemoError::Parse(
            "replay selection is outside verified ticks".to_owned(),
        ));
    }
    ranges.extend(request.event_ticks.iter().map(|&tick| [tick, tick]));
    if ranges.is_empty() {
        return Err(DemoError::Unavailable {
            capability: "replay",
            reason: "analysis has no replay ranges".to_owned(),
        });
    }
    ranges.sort_unstable();
    let mut merged: Vec<[u64; 2]> = Vec::new();
    for [start, end] in ranges {
        if let Some(last) = merged.last_mut().filter(|last| start <= last[1] + 1) {
            last[1] = last[1].max(end);
        } else {
            merged.push([start, end]);
        }
    }
    Ok(merged)
}

struct ExactTicks<'a> {
    available: &'a [u64],
    cancellation: &'a ParseCancellation,
    ticks: &'a mut BTreeSet<u64>,
    jumps: HashMap<u32, u64>,
    pulled: BTreeSet<u32>,
    bounce_counts: HashMap<u32, u64>,
    bounces: &'a mut BTreeSet<u64>,
}

impl ExactTicks<'_> {
    // grenade_thrown is the projectile spawn. Both the pull and the release
    // happen earlier, sometimes entirely between two retained world samples.
    fn grenade_pin(&mut self, tick: u64, handle: u32, pulled: bool) {
        let changed = if pulled {
            self.pulled.insert(handle)
        } else {
            self.pulled.remove(&handle)
        };
        if changed && self.available.binary_search(&tick).is_ok() {
            self.ticks.insert(tick);
        }
    }

    // GOTV does not emit grenade_bounce. The projectile's count increases
    // on the packet with the reflected velocity and a different spin axis.
    fn grenade_bounce(&mut self, tick: u64, handle: u32, count: u64) {
        if self
            .bounce_counts
            .insert(handle, count)
            .is_some_and(|previous| previous < count)
            && let Ok(index) = self.available.binary_search(&tick)
        {
            self.bounces.insert(tick);
            if index > 0 && self.available[index - 1] + 1 == tick {
                self.bounces.insert(tick - 1);
            }
        }
    }
}

impl Observer for ExactTicks<'_> {
    fn interests(&self) -> Interests {
        Interests::BASE_GAME_EVENT
            | Interests::TICK_END
            | Interests::ENTITY_STATE
            | Interests::ENTITY_EVENTS
    }

    fn on_entity(
        &mut self,
        context: &Context,
        event: EntityEvents,
        entity: &Entity,
    ) -> ObserverResult {
        let class = entity.class().name();
        if class.ends_with("Projectile") {
            if event == EntityEvents::Deleted {
                self.bounce_counts.remove(&entity.handle());
            } else if let Some(count) = entity.get_property("m_nBounces").ok().and_then(unsigned) {
                self.grenade_bounce(u64::from(context.tick()), entity.handle(), count);
            }
            return Ok(());
        }
        if class.ends_with("Grenade") || class == "CFlashbang" {
            if event == EntityEvents::Deleted {
                self.pulled.remove(&entity.handle());
            } else if let Ok(FieldValue::Boolean(pulled)) = entity.get_property("m_bPinPulled") {
                self.grenade_pin(u64::from(context.tick()), entity.handle(), *pulled);
            }
            return Ok(());
        }
        if class != "CCSPlayerPawn" {
            return Ok(());
        }
        let handle = entity.handle();
        if event == EntityEvents::Deleted {
            self.jumps.remove(&handle);
            return Ok(());
        }
        // GOTV demos can omit player_jump. The pawn's last actual jump
        // advances on takeoff and uses a different clock from the demo tick.
        if let Some(jump) = entity
            .get_property("m_pMovementServices.m_nLastJumpTick")
            .ok()
            .and_then(unsigned)
        {
            let previous = self.jumps.insert(handle, jump);
            let tick = u64::from(context.tick());
            if event == EntityEvents::Updated
                && previous.is_some_and(|previous| jump > previous)
                && self.available.binary_search(&tick).is_ok()
            {
                self.ticks.insert(tick);
            }
        }
        Ok(())
    }

    fn on_game_event(&mut self, context: &Context, event: &GameEvent) -> ObserverResult {
        let tick = u64::from(context.tick());
        if self.available.binary_search(&tick).is_ok()
            && context.game_events().iter().any(|(id, definition)| {
                id == event.id()
                    && matches!(
                        definition.name(),
                        "player_death"
                            | "player_hurt"
                            | "weapon_fire"
                            | "player_jump"
                            | "grenade_thrown"
                    )
            })
        {
            self.ticks.insert(tick);
        }
        Ok(())
    }

    fn on_tick_end(&mut self, _: &Context) -> ObserverResult {
        self.cancellation.check()?;
        Ok(())
    }
}

fn sample_ticks(
    candidates: impl Iterator<Item = u64> + Clone,
    required: &BTreeSet<u64>,
    maximum: usize,
) -> DemoResult<Vec<u64>> {
    let Some(slots) = maximum.checked_sub(required.len()) else {
        return Err(DemoError::ParserResourceLimit {
            resource: "replay_frames".to_owned(),
            limit: maximum,
            actual: required.len(),
        });
    };
    let alternate = candidates
        .clone()
        .step_by(2)
        .filter(|tick| !required.contains(tick));
    if alternate.clone().count() <= slots {
        let mut selected: Vec<_> = alternate.chain(required.iter().copied()).collect();
        selected.sort_unstable();
        return Ok(selected);
    }
    // Spread the remaining budget evenly across non-event packets on longer matches.
    Ok(evenly_sample_ticks(candidates, required, slots)
        .into_iter()
        .collect())
}

fn evenly_sample_ticks(
    candidates: impl Iterator<Item = u64>,
    required: &BTreeSet<u64>,
    slots: usize,
) -> BTreeSet<u64> {
    let mut selected = required.clone();
    let optional: Vec<_> = candidates.filter(|tick| !required.contains(tick)).collect();
    if slots == 0 {
        return selected;
    }
    let mut fraction = optional.len() - slots;
    for tick in optional.iter().copied() {
        fraction += slots;
        if fraction >= optional.len() {
            selected.insert(tick);
            fraction -= optional.len();
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bounce_keeps_both_sides_without_redistributing_unrelated_packets() {
        let mut selection = DenseTicks {
            samples: vec![100, 104, 108, 112, 118, 122],
            packets: (100..=112).chain(118..=122).collect(),
            required: BTreeSet::from([100, 108, 122]),
            bounces: BTreeSet::new(),
            has_exact_events: true,
        };
        let mut observer = ExactTicks {
            available: &selection.packets,
            cancellation: &ParseCancellation::default(),
            ticks: &mut selection.required,
            jumps: HashMap::new(),
            pulled: BTreeSet::new(),
            bounce_counts: HashMap::new(),
            bounces: &mut selection.bounces,
        };
        // A repeated count, a different entity and an omitted range must
        // not manufacture contacts or a packet on the other side of a gap.
        for (tick, handle, count) in [
            (101, 8, 0),
            (102, 9, 2),
            (107, 8, 1),
            (108, 8, 1),
            (115, 9, 3),
            (118, 8, 2),
        ] {
            observer.grenade_bounce(tick, handle, count);
        }
        assert_eq!(selection.bounces, BTreeSet::from([106, 107, 118]));
        selection.include_bounces(10).unwrap();
        assert_eq!(selection.samples, [100, 104, 106, 107, 108, 112, 118, 122]);
        selection.include_bounces(6).unwrap();
        assert_eq!(selection.samples, [100, 106, 107, 108, 118, 122]);
        assert!(selection.include_bounces(5).is_err());
    }

    #[test]
    fn thinning_keeps_grenade_pin_pull_and_release_before_the_projectile() {
        let available: Vec<_> = (100..=120).collect();
        let mut ticks = BTreeSet::from([119]);
        let mut observer = ExactTicks {
            available: &available,
            cancellation: &ParseCancellation::default(),
            ticks: &mut ticks,
            jumps: HashMap::new(),
            pulled: BTreeSet::new(),
            bounce_counts: HashMap::new(),
            bounces: &mut BTreeSet::new(),
        };
        for (tick, pin) in [
            (101, false),
            (107, true),
            (110, true),
            (113, false),
            (115, false),
        ] {
            observer.grenade_pin(tick, 42, pin);
        }
        assert_eq!(sample_ticks(100..=120, &ticks, 3).unwrap(), [107, 113, 119]);
    }

    #[test]
    fn thinning_preserves_eye_packets_recoil_steps_and_gaps() {
        use vibe_cs_domain::{
            ReplayEyeSample, ReplayKickSample, ReplayMotion, ReplayPlayer, ReplayView,
        };

        let mut frames: Vec<_> = [100, 103, 106, 120, 229, 234]
            .into_iter()
            .map(|tick| ReplayFrame {
                tick,
                weapon_fires: vec![],
                players: vec![ReplayPlayer {
                    id: "7".into(),
                    name: "A".into(),
                    team: "T".into(),
                    position: [1., 2., 3.],
                    yaw: 20.,
                    pitch: 30.,
                    health: 100,
                    armor: 20,
                    alive: true,
                    weapon: String::new(),
                    input: None,
                    side: None,
                    character: None,
                    duck: 0.,
                    weapon_item: None,
                    weapon_paint: None,
                    pose: None,
                    view: None,
                    inventory: None,
                    motion: Some(ReplayMotion {
                        pawn_entity: Some(7),
                        eye_offset_z: Some(63.),
                        ..ReplayMotion::default()
                    }),
                }],
                projectiles: vec![],
                bomb: None,
            })
            .collect();
        let kick = |time, angle| ReplayKickSample {
            time,
            angles: [angle; 5],
        };
        frames[0].players[0].view = Some(Box::new(ReplayView {
            eyes: vec![],
            kicks: vec![kick(768, 1.)],
        }));
        frames[1].players[0].view = Some(Box::new(ReplayView {
            eyes: vec![ReplayEyeSample {
                offset: 2,
                position: [2., 3., 4.],
                eye_z: 61.,
                pitch: 2.,
                yaw: 4.,
            }],
            kicks: vec![kick(0, 2.), kick(64, 1.5)],
        }));
        let mut keep = BTreeSet::from([100, 234]);
        protect_view_intervals(&frames, &mut keep);
        assert_eq!(keep, BTreeSet::from([100, 106, 120, 229, 234]));
        retain_frames(&mut frames, &keep);
        let view = frames[0].players[0].view.as_ref().unwrap();
        assert!(view.valid());
        assert_eq!(
            view.eyes.iter().map(|eye| eye.offset).collect::<Vec<_>>(),
            [3, 5]
        );
        assert_eq!(view.eyes[0].position, [1., 2., 3.]);
        assert_eq!(view.kicks, [kick(768, 1.), kick(768, 2.), kick(832, 1.5)]);
        let mut keep = BTreeSet::from([100, 234]);
        protect_view_intervals(&frames, &mut keep);
        assert_eq!(keep, BTreeSet::from([100, 106, 120, 229, 234]));
    }

    #[test]
    fn a_two_tick_grid_keeps_off_grid_event_packets() {
        let ticks = sample_ticks(10..=22, &BTreeSet::from([10, 13, 17, 22]), 9).unwrap();
        assert_eq!(ticks, [10, 12, 13, 14, 16, 17, 18, 20, 22]);
    }

    #[test]
    fn longer_selections_fit_the_budget_and_keep_all_required_packets() {
        let required = BTreeSet::from([1, 23, 31, 89, 100]);
        let ticks = sample_ticks(1..=100, &required, 30).unwrap();
        assert_eq!(ticks.len(), 30);
        assert!(
            required
                .iter()
                .all(|tick| ticks.binary_search(tick).is_ok())
        );
        assert!(ticks.windows(2).all(|pair| pair[1] - pair[0] <= 5));
        assert!(sample_ticks(1..=100, &required, 4).is_err());
    }
}
