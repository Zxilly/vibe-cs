use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, DemoRecord, DomainError, HeatPoint, MatchAnalysis,
    ReplayFidelityMetadata, ReplayFrame,
};

#[async_trait]
pub trait AnalysisProgressReporter: Send + Sync + std::fmt::Debug {
    async fn parser_started(&self) -> Result<(), DomainError>;
}

/// Run-scoped cancellation observed by every blocking boundary of an analysis owner.
#[derive(Debug, Clone)]
pub struct AnalysisCancellation {
    receiver: tokio::sync::watch::Receiver<bool>,
    _keepalive: Arc<tokio::sync::watch::Sender<bool>>,
}

/// Capability that signals one run-scoped analysis cancellation.
#[derive(Debug, Clone)]
pub struct AnalysisCancellationSource {
    sender: Arc<tokio::sync::watch::Sender<bool>>,
}

impl AnalysisCancellation {
    #[must_use]
    pub fn channel() -> (AnalysisCancellationSource, Self) {
        let (sender, receiver) = tokio::sync::watch::channel(false);
        let sender = Arc::new(sender);
        (
            AnalysisCancellationSource {
                sender: Arc::clone(&sender),
            },
            Self {
                receiver,
                _keepalive: sender,
            },
        )
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.receiver.borrow()
    }

    pub async fn cancelled(&self) {
        let mut receiver = self.receiver.clone();
        let _ = receiver.wait_for(|cancelled| *cancelled).await;
    }
}

impl Default for AnalysisCancellation {
    fn default() -> Self {
        Self::channel().1
    }
}

impl AnalysisCancellationSource {
    pub fn cancel(&self) {
        self.sender.send_replace(true);
    }
}
#[async_trait]
pub trait AnalysisPort: Send + Sync + std::fmt::Debug {
    async fn validate_input(
        &self,
        demo: DemoRecord,
        cancellation: AnalysisCancellation,
    ) -> Result<AnalysisInputFingerprint, DomainError>;
    async fn analyze(
        &self,
        demo: DemoRecord,
        progress: Arc<dyn AnalysisProgressReporter>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError>;
    async fn replay(&self, demo: DemoRecord) -> Result<ReplayPayload, DomainError>;
    async fn replay_binary(&self, demo: DemoRecord) -> Result<Bytes, DomainError> {
        let payload = self.replay(demo).await?;
        tokio::task::spawn_blocking(move || crate::encode_replay_binary(&payload).map(Bytes::from))
            .await
            .map_err(|error| {
                DomainError::Internal(format!("replay encoder task failed: {error}"))
            })?
    }
    async fn replay_from_run(
        &self,
        _run_id: uuid::Uuid,
    ) -> Result<std::sync::Arc<ReplayPayload>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "producer-bound replay adapter".to_owned(),
        ))
    }
    /// Dense camera samples with one bracketing frame on either side.
    async fn replay_frames_from_run(
        &self,
        _run_id: uuid::Uuid,
        _start_tick: u64,
        _end_tick: u64,
    ) -> Result<Vec<vibe_cs_domain::ReplayFrame>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "indexed replay frames".to_owned(),
        ))
    }
    /// Non-blocking cache-only lookup for indexed replay frames.
    ///
    /// Returns `Ok(None)` when the replay artifact is not yet cached on disk,
    /// avoiding a cold demo parse for lightweight surfaces such as filmstrips.
    async fn cached_replay_frames_from_run(
        &self,
        _run_id: uuid::Uuid,
        _start_tick: u64,
        _end_tick: u64,
    ) -> Result<Option<Vec<vibe_cs_domain::ReplayFrame>>, DomainError> {
        Ok(None)
    }
    /// Returns the selected round's full Agent evidence, including replay-timed map props.
    async fn replay_round(
        &self,
        _run_id: uuid::Uuid,
        _round: u32,
    ) -> Result<vibe_cs_domain::RoundReplayArtifact, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "selected-round replay adapter".to_owned(),
        ))
    }
    async fn heatmap(&self, demo: DemoRecord) -> Result<Vec<HeatPoint>, DomainError>;
    async fn replay_cache_status(&self) -> Result<ReplayCacheStatus, DomainError>;
    async fn clear_replay_cache(&self) -> Result<ReplayCacheCleanup, DomainError>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayCacheState {
    Hit,
    Generated,
    Bypassed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayCacheMetadata {
    pub state: ReplayCacheState,
    pub key: Option<String>,
    pub bytes: u64,
    pub generated_at: Option<DateTime<Utc>>,
    pub repaired: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[ts(export)]
pub struct ReplayPayload {
    pub he_detonations: Vec<vibe_cs_domain::ReplayHeDetonation>,
    pub bullet_traces: Vec<vibe_cs_domain::ReplayBulletTrace>,
    pub hurt_events: Vec<vibe_cs_domain::ReplayHurtEvent>,
    pub death_events: Vec<vibe_cs_domain::ReplayDeathEvent>,
    pub grenade_throw_events: Vec<vibe_cs_domain::ReplayGrenadeThrowEvent>,
    pub frames: Vec<ReplayFrame>,
    pub fidelity: ReplayFidelityMetadata,
    pub cache: ReplayCacheMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayCacheStatus {
    pub entries: u64,
    pub bytes: u64,
    pub maximum_entries: u64,
    pub maximum_bytes: u64,
    pub scan_complete: bool,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct ReplayCacheCleanup {
    pub removed_entries: u64,
    pub freed_bytes: u64,
    pub failed_entries: u64,
    pub scan_complete: bool,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReviewScope {
    Match,
    Highlights,
    Player,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReviewTone {
    Analytical,
    Coach,
    Direct,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct LlmReviewRequest {
    pub scope: ReviewScope,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub player_id: Option<String>,
    pub highlight_ids: Vec<String>,
    pub tone: ReviewTone,
}

fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct LlmReviewResult {
    pub demo_id: Uuid,
    pub scope: ReviewScope,
    pub player_id: Option<String>,
    pub highlight_ids: Vec<String>,
    pub tone: ReviewTone,
    pub commentary: String,
    pub evidence_ids: Vec<String>,
    pub evidence_sha256: String,
    pub provider: String,
    pub model: String,
    pub generated_at: DateTime<Utc>,
    pub cached: bool,
}

#[async_trait]
pub trait ReviewPort: Send + Sync + std::fmt::Debug {
    async fn review(
        &self,
        demo_id: Uuid,
        request: LlmReviewRequest,
    ) -> Result<LlmReviewResult, DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledReviewPort;

#[async_trait]
impl ReviewPort for DisabledReviewPort {
    async fn review(
        &self,
        _demo_id: Uuid,
        _request: LlmReviewRequest,
    ) -> Result<LlmReviewResult, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "AI review adapter".to_owned(),
        ))
    }
}

#[derive(Debug, Default)]
pub struct DisabledAnalysisPort;

#[async_trait]
impl AnalysisPort for DisabledAnalysisPort {
    async fn validate_input(
        &self,
        _demo: DemoRecord,
        _cancellation: AnalysisCancellation,
    ) -> Result<AnalysisInputFingerprint, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "Demo analysis adapter".to_owned(),
        ))
    }

    async fn analyze(
        &self,
        _demo: DemoRecord,
        _progress: Arc<dyn AnalysisProgressReporter>,
        _cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "demo analysis adapter".to_owned(),
        ))
    }

    async fn replay(&self, _demo: DemoRecord) -> Result<ReplayPayload, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "replay adapter".to_owned(),
        ))
    }

    async fn heatmap(&self, _demo: DemoRecord) -> Result<Vec<HeatPoint>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "heatmap adapter".to_owned(),
        ))
    }

    async fn replay_cache_status(&self) -> Result<ReplayCacheStatus, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "replay cache adapter".to_owned(),
        ))
    }

    async fn clear_replay_cache(&self) -> Result<ReplayCacheCleanup, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "replay cache adapter".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::AnalysisCancellation;

    #[tokio::test]
    async fn analysis_cancellation_has_no_lost_wakeup_for_late_or_parallel_waiters() {
        for _ in 0..128 {
            let (source, cancellation) = AnalysisCancellation::channel();
            let waiters = (0..8)
                .map(|_| {
                    let cancellation = cancellation.clone();
                    tokio::spawn(async move { cancellation.cancelled().await })
                })
                .collect::<Vec<_>>();
            tokio::task::yield_now().await;
            source.cancel();
            cancellation.cancelled().await;
            for waiter in waiters {
                tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
                    .await
                    .expect("parallel cancellation waiter")
                    .expect("waiter task");
            }

            let late = cancellation.clone();
            tokio::time::timeout(std::time::Duration::from_secs(1), late.cancelled())
                .await
                .expect("late waiter observes retained cancellation");
        }
    }
}
