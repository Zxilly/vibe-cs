use serde_json::json;
use vibe_cs_domain::{EventKind, ReplayFrame, TimelineEvent};

use super::apply_replay_state;
use crate::{
    DemoResult,
    replay_projectiles::{InfernoFlames, InfernoSample, SmokeEvidence},
};

mod effects;
mod heatmap;

fn utility_frames(events: &[TimelineEvent]) -> DemoResult<Vec<ReplayFrame>> {
    utility_frames_with_flames(events, &InfernoFlames::new())
}

fn utility_frames_with_flames(
    events: &[TimelineEvent],
    inferno_flames: &InfernoFlames,
) -> DemoResult<Vec<ReplayFrame>> {
    let ticks = events
        .iter()
        .map(|event| event.tick)
        .collect::<std::collections::BTreeSet<_>>();
    let mut frames = ticks
        .into_iter()
        .map(|tick| ReplayFrame {
            weapon_fires: Vec::new(),
            tick,
            players: Vec::new(),
            projectiles: Vec::new(),
            bomb: None,
        })
        .collect::<Vec<_>>();
    apply_replay_state(
        &mut frames,
        events,
        inferno_flames,
        &SmokeEvidence::default(),
    )?;
    Ok(frames)
}

fn event(kind: EventKind, tick: u64, position: Option<[f64; 3]>) -> TimelineEvent {
    TimelineEvent {
        id: format!("event-{tick}"),
        tick,
        seconds: f64::from(u32::try_from(tick).unwrap_or(u32::MAX)) / 64.0,
        kind,
        actor: Some("attacker".to_owned()),
        target: Some("victim".to_owned()),
        weapon: Some("ak47".to_owned()),
        headshot: false,
        penetrated: false,
        position,
        detail: json!({"health": 63, "armor": 20}),
    }
}

fn named_grenade(name: &str, tick: u64, position: [f64; 3]) -> TimelineEvent {
    let mut event = event(EventKind::Grenade, tick, Some(position));
    event.id = format!("{name}-{tick}-1");
    event.weapon = None;
    event
}

fn inferno_sample(serial: u64, start_tick: u64, positions: Vec<[f64; 3]>) -> InfernoSample {
    InfernoSample {
        incendiary: None,
        serial,
        start_tick: Some(start_tick),
        positions,
    }
}

fn frames_at(ticks: &[u64]) -> Vec<ReplayFrame> {
    ticks
        .iter()
        .map(|&tick| ReplayFrame {
            tick,
            players: Vec::new(),
            projectiles: Vec::new(),
            weapon_fires: Vec::new(),
            bomb: None,
        })
        .collect()
}
