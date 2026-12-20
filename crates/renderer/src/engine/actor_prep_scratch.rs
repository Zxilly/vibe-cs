//! Persistent Stage 3 scratch storage: actor preparation reuses these buffers every frame so
//! steady-state prepare stops reallocating draw queues, shadow casters, muzzle transforms, and mag drops.

use std::collections::HashMap;

use crate::{
    fx_gpu::{MagDropEvent, WeaponAttachmentTransforms},
    shadows_gpu::ShadowCasterBounds,
};

use super::types::QueuedCosmetic;

/// Capacity-retaining buffers lent to `prepare_actors_stage` and returned at frame end.
#[derive(Default)]
pub(crate) struct ActorPrepScratch {
    pub(super) queued_draws: Vec<QueuedCosmetic>,
    /// Body casts in full, with just its legs visible in first person.
    pub(super) local_pov_legs: Vec<QueuedCosmetic>,
    /// The local loadout participates only in the shadow passes.
    pub(super) local_pov_weapons: Vec<QueuedCosmetic>,
    pub(super) dynamic_casters: Vec<ShadowCasterBounds>,
    pub(super) player_muzzle_transforms: HashMap<String, WeaponAttachmentTransforms>,
    pub(super) emitted_mag_drops: Vec<MagDropEvent>,
}

impl ActorPrepScratch {
    /// Lends the cleared buffers (allocations retained) to one frame's actor preparation.
    pub(super) fn begin_frame(&mut self) -> Self {
        let mut frame = std::mem::take(self);
        frame.queued_draws.clear();
        frame.local_pov_legs.clear();
        frame.local_pov_weapons.clear();
        frame.dynamic_casters.clear();
        frame.player_muzzle_transforms.clear();
        frame.emitted_mag_drops.clear();
        frame
    }
}
