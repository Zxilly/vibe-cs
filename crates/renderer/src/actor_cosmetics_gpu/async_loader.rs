//! Background worker thread for non-blocking CS2 agent/glove/weapon cosmetic VPK loading.
//!
//! Keeps VPK disk I/O, ZSTD decompression, BC7 texture decoding, and tangent welding completely
//! off the `wgpu` render thread so weapon switches and round starts never cause P99 frame hitches.

use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
};

use vibe_cs_source_assets::{Cs2AssetStore, NativeSkinnedModel};

use crate::gpu::GpuContext;

use super::{
    ActorCosmeticsCache, ActorPbrPipelines, AgentCacheKey, GpuCosmeticModel, WeaponCacheKey,
};

/// Maximum newly-decoded cosmetic models uploaded to the GPU per rendered frame so round-start
/// bursts spread smoothly across adjacent frames instead of producing a single-frame upload spike.
pub const MAX_COSMETIC_UPLOADS_PER_FRAME: usize = 2;

#[allow(
    clippy::large_enum_variant,
    reason = "Copy key avoids heap allocation per frame lookup in HashSet/HashMap"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CosmeticRequestKey {
    Agent(AgentCacheKey),
    Weapon(WeaponCacheKey),
}

enum WorkerCmd {
    SetWake(Box<dyn Fn() + Send>),
    Load {
        store: Arc<Cs2AssetStore>,
        key: Box<CosmeticRequestKey>,
    },
    Shutdown,
}

struct WorkerResult {
    key: CosmeticRequestKey,
    model: Option<NativeSkinnedModel>,
}

/// Non-blocking asynchronous cosmetic VPK loader feeding [`ActorCosmeticsCache`].
pub struct AsyncCosmeticsLoader {
    tx: Sender<WorkerCmd>,
    rx: Receiver<WorkerResult>,
    thread: Option<JoinHandle<()>>,
    in_flight: HashSet<CosmeticRequestKey>,
    failed: HashSet<CosmeticRequestKey>,
    ready_queue: VecDeque<(CosmeticRequestKey, NativeSkinnedModel)>,
}

impl std::fmt::Debug for AsyncCosmeticsLoader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsyncCosmeticsLoader")
            .field("in_flight", &self.in_flight.len())
            .field("ready_queue", &self.ready_queue.len())
            .field("failed", &self.failed.len())
            .finish_non_exhaustive()
    }
}

impl Default for AsyncCosmeticsLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl AsyncCosmeticsLoader {
    #[must_use]
    pub fn new() -> Self {
        let (tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (res_tx, rx) = mpsc::channel::<WorkerResult>();
        let handle = thread::Builder::new()
            .name("vibe-cs-cosmetic-loader".to_owned())
            .spawn(move || run_cosmetic_worker(&cmd_rx, &res_tx))
            .ok();
        Self {
            tx,
            rx,
            thread: handle,
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            ready_queue: VecDeque::new(),
        }
    }

    /// Notify the host worker without polling while playback is paused.
    pub(crate) fn set_wake(&self, wake: impl Fn() + Send + 'static) {
        let _ = self.tx.send(WorkerCmd::SetWake(Box::new(wake)));
    }

    pub(crate) fn has_ready_models(&self) -> bool {
        !self.ready_queue.is_empty()
    }

    /// Queues an asynchronous VPK load for `key` if not already in-flight or known-failed.
    pub fn enqueue_agent(&mut self, store: Arc<Cs2AssetStore>, key: AgentCacheKey) {
        self.enqueue(store, &CosmeticRequestKey::Agent(key));
    }

    /// Queues an asynchronous VPK load for `key` if not already in-flight or known-failed.
    pub fn enqueue_weapon(&mut self, store: Arc<Cs2AssetStore>, key: WeaponCacheKey) {
        self.enqueue(store, &CosmeticRequestKey::Weapon(key));
    }

    fn enqueue(&mut self, store: Arc<Cs2AssetStore>, key: &CosmeticRequestKey) {
        if self.in_flight.contains(key) || self.failed.contains(key) {
            return;
        }
        if self
            .tx
            .send(WorkerCmd::Load {
                store,
                key: Box::new(*key),
            })
            .is_ok()
        {
            self.in_flight.insert(*key);
        }
    }

    /// Drains completed background loads and uploads up to `max_uploads` models into `cache`.
    /// Returns the number of cosmetic models uploaded to the GPU this frame.
    pub fn drain_ready(
        &mut self,
        cache: &mut ActorCosmeticsCache,
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        max_uploads: usize,
    ) -> usize {
        while let Ok(res) = self.rx.try_recv() {
            if let Some(model) = res.model {
                self.ready_queue.push_back((res.key, model));
            } else {
                self.in_flight.remove(&res.key);
                self.failed.insert(res.key);
            }
        }

        let budget = max_uploads.max(1);
        let mut uploaded = 0usize;
        while uploaded < budget {
            let Some((key, native)) = self.ready_queue.pop_front() else {
                break;
            };
            // Keep queued keys in flight until upload so a redraw cannot schedule
            // another decode of a model that is already waiting for its budget.
            self.in_flight.remove(&key);
            match key {
                CosmeticRequestKey::Agent(ak) => {
                    if cache.peek_agent(ak).is_none() {
                        let model = GpuCosmeticModel::upload(gpu, pipelines, &native, false);
                        cache.insert_agent(ak, model);
                        uploaded += 1;
                    }
                }
                CosmeticRequestKey::Weapon(wk) => {
                    if cache.peek_weapon(wk).is_none() {
                        let model = GpuCosmeticModel::upload(gpu, pipelines, &native, true);
                        cache.insert_weapon(wk, model);
                        uploaded += 1;
                    }
                }
            }
        }
        uploaded
    }

    /// Clears failure history (e.g. when a new [`Cs2AssetStore`] is attached).
    pub fn clear_failed(&mut self) {
        self.failed.clear();
    }

    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.in_flight.len()
    }
}

impl Drop for AsyncCosmeticsLoader {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_cosmetic_worker(rx: &Receiver<WorkerCmd>, tx: &Sender<WorkerResult>) {
    let mut wake: Option<Box<dyn Fn() + Send>> = None;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCmd::SetWake(callback) => wake = Some(callback),
            WorkerCmd::Shutdown => break,
            WorkerCmd::Load { store, key } => {
                let key = *key;
                let model = match key {
                    CosmeticRequestKey::Agent(ak) => store
                        .load_native_agent(
                            ak.character_def,
                            ak.mesh_group_mask,
                            ak.glove.map(vibe_cs_source_assets::GloveCacheKey::to_spec),
                            ak.first_person,
                        )
                        .ok(),
                    CosmeticRequestKey::Weapon(wk) => store
                        .load_native_weapon(
                            wk.item_def,
                            wk.paint.map(vibe_cs_source_assets::PaintCacheKey::to_spec),
                            wk.stickers
                                .map(|s| s.map(vibe_cs_source_assets::StickerSlotKey::to_spec)),
                            wk.stattrak,
                            wk.nametag,
                            wk.charm.map(vibe_cs_source_assets::CharmCacheKey::to_spec),
                            wk.first_person,
                            wk.material_group,
                        )
                        .ok(),
                };
                if tx.send(WorkerResult { key, model }).is_err() {
                    break;
                }
                if let Some(notify) = &wake {
                    notify();
                }
            }
        }
    }
}
