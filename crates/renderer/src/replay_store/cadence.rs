use std::collections::HashMap;

use super::{
    combat::{Fire, Trace},
    frames::ReplayFrames,
    tick_window,
};

#[derive(Debug, Clone, Copy)]
pub(super) struct Attribution {
    pub(super) fire: u32,
    pub(super) shot_index: u32,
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
    let mut by_weapon = HashMap::<_, Vec<usize>>::new();
    let eyes: Vec<_> = fires
        .iter()
        .zip(frame_indices)
        .enumerate()
        .map(|(index, (fire, &frame))| {
            by_weapon
                .entry((fire.actor, fire.weapon()))
                .or_default()
                .push(index);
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
        if let Some(index) = best {
            let fire = &fires[index];
            let shots = &by_weapon[&(fire.actor, fire.weapon())];
            let first =
                shots.partition_point(|&shot| frame_indices[shot] < trace_frame.saturating_sub(32));
            let last = shots.partition_point(|&shot| fires[shot].tick < fire.tick);
            trace.attribution = Some(Attribution {
                fire: index as u32,
                shot_index: (last - first) as u32,
            });
        }
    }
}
