//! Bounded LRU cache for GPU-uploaded CS2 agent, glove, and weapon cosmetic models.

use std::collections::{HashMap, VecDeque};

use vibe_cs_source_assets::{
    CharmCacheKey, CharmSpec, Cs2AssetStore, GloveCacheKey, GloveSpec, NametagText, PaintCacheKey,
    PaintSpec, Result as AssetResult, StickerSlotKey, StickerSlotSpec,
};

use crate::gpu::GpuContext;

use super::{ActorPbrPipelines, GpuCosmeticModel};
// ---------------------------------------------------------------------------
// Bounded LRU GPU Cosmetic Model Cache
// ---------------------------------------------------------------------------

/// Cache key for custom CS2 agents and 4-layer `.vcompmat` custom gloves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AgentCacheKey {
    pub character_def: u16,
    pub mesh_group_mask: Option<u64>,
    pub glove: Option<GloveCacheKey>,
    pub first_person: bool,
}

impl AgentCacheKey {
    #[must_use]
    pub fn new(
        character_def: u16,
        mesh_group_mask: Option<u64>,
        glove: Option<GloveSpec>,
        first_person: bool,
    ) -> Self {
        Self {
            character_def,
            mesh_group_mask,
            glove: glove.map(GloveSpec::quantized_key),
            first_person,
        }
    }
}

/// Cache key for CS2 weapon skins, 5-slot stickers, StatTrak, NameTag, and Charms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WeaponCacheKey {
    pub item_def: u16,
    pub paint: Option<PaintCacheKey>,
    pub stickers: [Option<StickerSlotKey>; 5],
    pub stattrak: bool,
    pub nametag: Option<NametagText>,
    pub charm: Option<CharmCacheKey>,
    pub first_person: bool,
    pub material_group: Option<&'static str>,
}

impl WeaponCacheKey {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        item_def: u16,
        paint: Option<PaintSpec>,
        stickers: [Option<StickerSlotSpec>; 5],
        stattrak: bool,
        nametag: Option<&str>,
        charm: Option<CharmSpec>,
        first_person: bool,
        material_group: Option<&'static str>,
    ) -> Self {
        Self {
            item_def,
            paint: paint.map(PaintSpec::quantized_key),
            stickers: stickers.map(|slot| slot.map(StickerSlotSpec::to_key)),
            stattrak,
            nametag: nametag.map(NametagText::new),
            charm: charm.map(CharmSpec::to_key),
            first_person,
            material_group,
        }
    }
}

#[allow(
    clippy::large_enum_variant,
    reason = "Copy key avoids heap allocation per frame lookup in LRU HashMap"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CosmeticKey {
    Agent(AgentCacheKey),
    Weapon(WeaponCacheKey),
}

/// Bounded LRU cache of GPU-uploaded custom agents, gloves, and decorated weapons.
#[derive(Debug)]
pub struct ActorCosmeticsCache {
    capacity: usize,
    entries: HashMap<CosmeticKey, GpuCosmeticModel>,
    lru_order: VecDeque<CosmeticKey>,
}

impl ActorCosmeticsCache {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(8);
        Self {
            capacity: cap,
            entries: HashMap::with_capacity(cap),
            lru_order: VecDeque::with_capacity(cap),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru_order.clear();
    }

    /// Rebinds every cached cosmetic model to the active map BRDF LUT & local parallax IBL.
    pub fn rebind_all_ibl(&mut self, device: &wgpu::Device, pipelines: &ActorPbrPipelines) {
        for model in self.entries.values_mut() {
            model.rebind_ibl(device, pipelines);
        }
    }

    #[must_use]
    pub fn peek_agent(&self, key: AgentCacheKey) -> Option<&GpuCosmeticModel> {
        self.entries.get(&CosmeticKey::Agent(key))
    }

    #[must_use]
    pub fn peek_weapon(&self, key: WeaponCacheKey) -> Option<&GpuCosmeticModel> {
        self.entries.get(&CosmeticKey::Weapon(key))
    }

    #[must_use]
    pub fn get_agent(&mut self, key: AgentCacheKey) -> Option<&GpuCosmeticModel> {
        let ck = CosmeticKey::Agent(key);
        if self.entries.contains_key(&ck) {
            self.touch(&ck);
            self.entries.get(&ck)
        } else {
            None
        }
    }

    #[must_use]
    pub fn get_agent_mut(&mut self, key: AgentCacheKey) -> Option<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Agent(key);
        if self.entries.contains_key(&ck) {
            self.touch(&ck);
            self.entries.get_mut(&ck)
        } else {
            None
        }
    }

    #[must_use]
    pub fn get_weapon(&mut self, key: WeaponCacheKey) -> Option<&GpuCosmeticModel> {
        let ck = CosmeticKey::Weapon(key);
        if self.entries.contains_key(&ck) {
            self.touch(&ck);
            self.entries.get(&ck)
        } else {
            None
        }
    }

    #[must_use]
    pub fn get_weapon_mut(&mut self, key: WeaponCacheKey) -> Option<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Weapon(key);
        if self.entries.contains_key(&ck) {
            self.touch(&ck);
            self.entries.get_mut(&ck)
        } else {
            None
        }
    }

    pub fn insert_agent(&mut self, key: AgentCacheKey, model: GpuCosmeticModel) {
        self.insert_inner(&CosmeticKey::Agent(key), model);
    }

    pub fn insert_weapon(&mut self, key: WeaponCacheKey, model: GpuCosmeticModel) {
        self.insert_inner(&CosmeticKey::Weapon(key), model);
    }

    /// Loads (or returns cached) a custom CS2 agent + optional custom gloves on demand.
    pub fn get_or_load_agent(
        &mut self,
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        store: &Cs2AssetStore,
        key: AgentCacheKey,
    ) -> AssetResult<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Agent(key);
        if self.entries.contains_key(&ck) {
            self.touch(&ck);
        } else {
            let glove = key.glove.map(GloveCacheKey::to_spec);
            let native = store.load_native_agent(
                key.character_def,
                key.mesh_group_mask,
                glove,
                key.first_person,
            )?;
            let uploaded = GpuCosmeticModel::upload(gpu, pipelines, &native, false);
            self.insert_inner(&ck, uploaded);
        }
        Ok(self
            .entries
            .get_mut(&ck)
            .expect("entry present after insert"))
    }

    /// Loads (or returns cached) a custom CS2 weapon with skins, 5-slot stickers, StatTrak,
    /// NameTag, and Charm on demand.
    pub fn get_or_load_weapon(
        &mut self,
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        store: &Cs2AssetStore,
        key: WeaponCacheKey,
    ) -> AssetResult<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Weapon(key);
        if self.entries.contains_key(&ck) {
            self.touch(&ck);
        } else {
            let native = store.load_native_weapon(
                key.item_def,
                key.paint.map(PaintCacheKey::to_spec),
                key.stickers.map(|slot| slot.map(StickerSlotKey::to_spec)),
                key.stattrak,
                key.nametag,
                key.charm.map(CharmCacheKey::to_spec),
                key.first_person,
                key.material_group,
            )?;
            let uploaded = GpuCosmeticModel::upload(gpu, pipelines, &native, true);
            self.insert_inner(&ck, uploaded);
        }
        Ok(self
            .entries
            .get_mut(&ck)
            .expect("entry present after insert"))
    }

    fn touch(&mut self, key: &CosmeticKey) {
        if let Some(pos) = self.lru_order.iter().position(|k| k == key) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(*key);
    }

    fn insert_inner(&mut self, key: &CosmeticKey, model: GpuCosmeticModel) {
        if let std::collections::hash_map::Entry::Occupied(mut occupied) = self.entries.entry(*key)
        {
            occupied.insert(model);
            self.touch(key);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.lru_order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.entries.insert(*key, model);
        self.lru_order.push_back(*key);
    }
}
