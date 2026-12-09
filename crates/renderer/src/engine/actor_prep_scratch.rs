//! Persistent Stage 3 scratch storage: actor preparation reuses these buffers every frame so
//! steady-state prepare stops reallocating draw queues, shadow casters, muzzle transforms, and mag drops.

use std::collections::HashMap;

use crate::{
    fx_gpu::{MagDropEvent, WeaponAttachmentTransforms},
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
}

impl ActorPrepScratch {
    /// Lends the cleared buffers (allocations retained) to one frame's actor preparation.
    pub(super) fn begin_frame(&mut self) -> Self {
        let mut frame = std::mem::take(self);
        frame.queued_draws.clear();
        frame.dynamic_casters.clear();
        frame.player_muzzle_transforms.clear();
        frame.emitted_mag_drops.clear();
        frame
    }

    /// Returns a finished frame's buffers to the persistent pool.
    pub(super) fn recycle(&mut self, out: ActorStageOutput) {
        *self = Self {
            queued_draws: out.queued_draws,
            dynamic_casters: out.dynamic_casters,
            player_muzzle_transforms: out.player_muzzle_transforms,
            emitted_mag_drops: out.emitted_mag_drops,
        };
    }
}
