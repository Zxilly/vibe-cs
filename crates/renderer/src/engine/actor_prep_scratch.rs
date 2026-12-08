//! Persistent Stage 3 scratch storage: actor preparation reuses these buffers every frame so
//! steady-state prepare stops reallocating draw queues, shadow casters, muzzle transforms, mag
//! drops, and the per-frame Kill-event index.

use std::collections::HashMap;

use crate::{
    fx_gpu::{MagDropEvent, WeaponAttachmentTransforms},
    scene::RenderCombatEvent,
    shadows_gpu::ShadowCasterBounds,
};

use super::{actors_stage::ActorStageOutput, types::QueuedCosmetic};

/// Capacity-retaining buffers lent to `prepare_actors_stage` and returned at frame end.
#[derive(Default)]
pub(crate) struct ActorPrepScratch {
    pub(super) queued_draws: Vec<QueuedCosmetic>,
    pub(super) dynamic_casters: Vec<ShadowCasterBounds>,
    pub(super) player_muzzle_transforms: HashMap<String, WeaponAttachmentTransforms>,
    pub(super) emitted_mag_drops: Vec<MagDropEvent>,
    pub(super) kill_event_indices: Vec<usize>,
}

impl ActorPrepScratch {
    /// Lends the cleared buffers (allocations retained) to one frame's actor preparation.
    pub(super) fn begin_frame(&mut self) -> Self {
        let mut frame = std::mem::take(self);
        frame.queued_draws.clear();
        frame.dynamic_casters.clear();
        frame.player_muzzle_transforms.clear();
        frame.emitted_mag_drops.clear();
        frame.kill_event_indices.clear();
        frame
    }

    /// Returns a finished frame's buffers to the persistent pool.
    pub(super) fn recycle(&mut self, out: ActorStageOutput) {
        *self = Self {
            queued_draws: out.queued_draws,
            dynamic_casters: out.dynamic_casters,
            player_muzzle_transforms: out.player_muzzle_transforms,
            emitted_mag_drops: out.emitted_mag_drops,
            kill_event_indices: out.kill_event_indices,
        };
    }
}

/// Rebuilds `out` with the indices of every `Kill` event in `events` (allocation reused).
pub(super) fn index_kill_events(events: &[RenderCombatEvent], out: &mut Vec<usize>) {
    out.clear();
    out.extend(
        events
            .iter()
            .enumerate()
            .filter(|(_, ev)| matches!(ev, RenderCombatEvent::Kill { .. }))
            .map(|(i, _)| i),
    );
}

/// Last-wins victim lookup over a snapshot's Kill events (no per-frame `HashMap`).
pub(super) struct KillEventIndex<'a> {
    events: &'a [RenderCombatEvent],
    kill_indices: &'a [usize],
}

impl<'a> KillEventIndex<'a> {
    pub(super) fn new(events: &'a [RenderCombatEvent], kill_indices: &'a [usize]) -> Self {
        Self {
            events,
            kill_indices,
        }
    }

    /// Latest Kill event whose victim is `victim_id` (same winner as the former map insert order).
    pub(super) fn get(&self, victim_id: &str) -> Option<&'a RenderCombatEvent> {
        self.kill_indices
            .iter()
            .rev()
            .filter_map(|&i| self.events.get(i))
            .find(|ev| matches!(ev, RenderCombatEvent::Kill { victim_id: v, .. } if v == victim_id))
    }
}
