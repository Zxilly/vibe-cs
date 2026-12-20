use super::{
    combat::{Fire, Trace},
    frames::ReplayFrames,
    tick_window,
};

/// The replay stores individual shots, not a recoil counter. Estimate the
/// end of a burst from a half-second gap between shots or a weapon change.
/// Counting all fires keeps the phase through a long spray, even when few
/// rounds have finite traces and the viewport seeks directly into the spray.
#[derive(Clone, Default)]
pub(super) struct Burst {
    tick: u32,
    weapon: u16,
    entity: Option<u32>,
    index: u32,
}

impl Burst {
    pub(super) fn record(
        &mut self,
        tick: u32,
        tick_rate: f64,
        weapon: u16,
        entity: Option<u32>,
    ) -> u32 {
        let continues = self.weapon == weapon
            && self.entity.zip(entity).is_none_or(|(a, b)| a == b)
            && f64::from(tick - self.tick) <= 0.5 * tick_rate;
        if continues {
            self.index += u32::from(tick != self.tick);
            self.entity = entity.or(self.entity);
        } else {
            self.index = 0;
            self.entity = entity;
        }
        self.weapon = weapon;
        self.tick = tick;
        self.index
    }
}

pub(super) fn attribute_traces(
    replay: &ReplayFrames,
    fires: &[Fire],
    frame_indices: &[usize],
    traces: &mut [Trace],
) {
    if fires.is_empty() || traces.is_empty() {
        return;
    }
    let eyes: Vec<_> = fires
        .iter()
        .zip(frame_indices)
        .map(|(fire, &frame)| {
            if let Some(ray) = fire.ray {
                return Some(ray.origin.map(f64::from));
            }
            replay.frames[frame].player(fire.actor).map(|player| {
                let [x, y, z] = player.position.map(f64::from);
                let offset = player
                    .motion
                    .eye_offset_z
                    .map_or(64.0 - 18.0 * f64::from(player.duck), f64::from);
                [x, y, z + offset]
            })
        })
        .collect();

    let mut last_tick = None;
    let mut trace_frame = 0;
    let mut candidates = 0..0;
    for trace in traces {
        if last_tick != Some(trace.tick) {
            trace_frame = replay.frame_index(f64::from(trace.tick));
            candidates = tick_window(
                fires,
                f64::from(trace.tick) - 1.0,
                f64::from(trace.tick) + 1.0,
                |fire| f64::from(fire.tick),
            );
            last_tick = Some(trace.tick);
        }
        let mut best = None;
        let mut closest = 96.0 * 96.0;
        for index in candidates.clone() {
            if frame_indices[index].abs_diff(trace_frame) > 1 {
                continue;
            }
            if let Some(eye) = eyes[index] {
                let dist = eye
                    .into_iter()
                    .zip(trace.start)
                    .map(|(a, b)| (a - f64::from(b)).powi(2))
                    .sum::<f64>();
                if dist < closest {
                    best = Some(index);
                    closest = dist;
                }
            }
        }
        trace.fire = best.map(|index| index as u32);
    }
}

#[test]
fn burst_counts_missing_traces_and_resets_on_idle_or_weapon_change() {
    for rate in [64, 128] {
        let mut burst = Burst::default();
        let step = rate / 12;
        let mut tick = 100;
        for shot in 0..30 {
            let entity = (shot != 28).then_some(24);
            assert_eq!(burst.record(tick, f64::from(rate), 33, entity), shot);
            tick += step;
        }
        let mut shoot = |tick, weapon, entity| burst.record(tick, f64::from(rate), weapon, entity);
        assert_eq!(shoot(tick, 33, Some(80)), 0);
        assert_eq!(shoot(tick + step, 33, Some(80)), 1);
        assert_eq!(shoot(tick + 2 * step, 7, None), 0);
        assert_eq!(shoot(tick + 3 * step, 7, None), 1);
        assert_eq!(shoot(tick + rate, 7, None), 0);
    }
}
