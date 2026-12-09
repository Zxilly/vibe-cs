use std::{collections::HashMap, sync::Arc};

use crate::{
    scene::RenderUtilityState,
    smoke_gpu::{SmokeVoxelFields, SmokeVoxelRuns, decode_smoke_field_cells},
};

use super::types::hash_u64;

struct DecodedField {
    key: (usize, u64),
    runs: SmokeVoxelRuns,
}

#[derive(Default)]
struct CachedFields {
    current: Option<Arc<DecodedField>>,
    previous: Option<Arc<DecodedField>>,
    voxel_key: u64,
    generation: u64,
}

impl CachedFields {
    fn update(&mut self, current: Option<&[u8]>, previous: Option<&[u8]>) {
        let decode = |bytes: &[u8]| {
            let key = (bytes.len(), hash_u64(&bytes));
            [&self.current, &self.previous]
                .into_iter()
                .flatten()
                .find(|field| field.key == key)
                .cloned()
                .unwrap_or_else(|| {
                    Arc::new(DecodedField {
                        key,
                        runs: decode_smoke_field_cells(bytes),
                    })
                })
        };
        let current = current.map(decode);
        let previous = previous.map(decode);
        self.voxel_key = hash_u64(&(
            current.as_ref().map(|field| field.key),
            previous.as_ref().map(|field| field.key),
        ));
        self.current = current;
        self.previous = previous;
    }
}

#[derive(Default)]
pub(super) struct SmokeFieldCache {
    fields: HashMap<u64, CachedFields>,
    generation: u64,
}

pub(super) fn utility_id(util: &RenderUtilityState, index: usize) -> u64 {
    util.id.as_ref().map_or(index as u64 + 1, hash_u64)
}

impl SmokeFieldCache {
    pub(super) fn ingest(&mut self, utilities: &mut [RenderUtilityState]) {
        self.generation += 1;
        for (index, utility) in utilities.iter_mut().enumerate() {
            if !utility.kind.to_ascii_lowercase().contains("smoke") {
                continue;
            }
            let id = utility_id(utility, index);
            let has_payload = utility.smoke_field.is_some() || utility.prev_smoke_field.is_some();
            let current = utility.smoke_field.take().filter(|bytes| !bytes.is_empty());
            let previous = utility
                .prev_smoke_field
                .take()
                .filter(|bytes| !bytes.is_empty());
            if current.is_some() || previous.is_some() {
                let entry = self.fields.entry(id).or_default();
                entry.update(current.as_deref(), previous.as_deref());
                entry.generation = self.generation;
            } else if !has_payload
                && utility.id.is_some()
                && let Some(entry) = self.fields.get_mut(&id)
            {
                // The frontend elides both fields of an acknowledged keyframe pair together.
                entry.generation = self.generation;
            }
        }
        self.fields
            .retain(|_, fields| fields.generation == self.generation);
    }

    pub(super) fn get(&self, id: u64) -> Option<SmokeVoxelFields<'_>> {
        let fields = self.fields.get(&id)?;
        Some(SmokeVoxelFields {
            current: &fields.current.as_ref()?.runs,
            previous: fields.previous.as_ref().map(|field| &field.runs),
            voxel_key: fields.voxel_key,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elision_reuses_runs_and_adjacent_keyframes_reuse_the_previous_decode() {
        let mut cache = SmokeFieldCache::default();
        let mut smoke = RenderUtilityState {
            id: Some("s1".into()),
            kind: "smoke".into(),
            smoke_field: Some(vec![0, 0, 1, 255]),
            ..Default::default()
        };
        let id = utility_id(&smoke, 0);
        cache.ingest(std::slice::from_mut(&mut smoke));
        let first = cache.fields[&id].current.as_ref().unwrap().clone();
        let first_key = cache.get(id).unwrap().voxel_key;
        assert!(smoke.smoke_field.is_none());
        cache.ingest(std::slice::from_mut(&mut smoke));
        assert_eq!(cache.get(id).unwrap().voxel_key, first_key);
        assert!(Arc::ptr_eq(
            cache.fields[&id].current.as_ref().unwrap(),
            &first
        ));

        smoke.prev_smoke_field = Some(vec![0, 0, 1, 255]);
        smoke.smoke_field = Some(vec![0, 0, 2, 255]);
        cache.ingest(std::slice::from_mut(&mut smoke));
        assert_ne!(cache.get(id).unwrap().voxel_key, first_key);
        assert!(Arc::ptr_eq(
            cache.fields[&id].previous.as_ref().unwrap(),
            &first
        ));
        smoke.smoke_field = Some(vec![]);
        cache.ingest(std::slice::from_mut(&mut smoke));
        assert!(cache.get(id).is_none());
        smoke.smoke_field = Some(vec![0, 0, 1, 255]);
        cache.ingest(std::slice::from_mut(&mut smoke));
        cache.ingest(&mut []);
        assert!(cache.get(id).is_none());
    }
}
