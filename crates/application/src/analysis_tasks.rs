use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use tokio::sync::watch;
use uuid::Uuid;

use crate::{AnalysisCancellation, AnalysisCancellationSource};

#[derive(Debug)]
struct AnalysisTaskEntry {
    cancellation: AnalysisCancellationSource,
    settled: watch::Sender<bool>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct AnalysisTaskRegistry {
    entries: Arc<Mutex<HashMap<Uuid, AnalysisTaskEntry>>>,
}

impl AnalysisTaskRegistry {
    pub(crate) fn register(&self, run_id: Uuid) -> Option<AnalysisTaskGuard> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.contains_key(&run_id) {
            return None;
        }
        let (cancellation, token) = AnalysisCancellation::channel();
        let (settled, _) = watch::channel(false);
        entries.insert(
            run_id,
            AnalysisTaskEntry {
                cancellation,
                settled,
            },
        );
        Some(AnalysisTaskGuard {
            registry: self.clone(),
            run_id,
            token,
        })
    }

    pub(crate) fn cancel(&self, run_id: Uuid) -> Option<watch::Receiver<bool>> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = entries.get(&run_id)?;
        entry.cancellation.cancel();
        Some(entry.settled.subscribe())
    }

    pub(crate) fn has_owner(&self, run_id: Uuid) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&run_id)
    }

    fn remove(&self, run_id: Uuid) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entries.remove(&run_id) {
            entry.settled.send_replace(true);
        }
    }
}

#[derive(Debug)]
pub(crate) struct AnalysisTaskGuard {
    registry: AnalysisTaskRegistry,
    run_id: Uuid,
    token: AnalysisCancellation,
}

impl AnalysisTaskGuard {
    pub(crate) fn cancellation(&self) -> AnalysisCancellation {
        self.token.clone()
    }
}

impl Drop for AnalysisTaskGuard {
    fn drop(&mut self) {
        self.registry.remove(self.run_id);
    }
}
