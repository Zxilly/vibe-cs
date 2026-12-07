use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRunDetail, DemoRecord, DemoStatus, DomainError, HeatPoint,
    MatchAnalysis,
};

use super::runner::ensure_not_cancelled;
use crate::{AnalysisCancellation, AnalysisProgressReporter};

mod cancellation;
mod contract;
mod failure_recovery;
mod storage_resilience;

#[derive(Debug)]
pub(super) struct BlockingAnalysis {
    pub(super) calls: AtomicUsize,
    pub(super) validations: AtomicUsize,
    pub(super) entered: tokio::sync::Notify,
    pub(super) release: tokio::sync::Notify,
    fail_after_release: bool,
}

impl Default for BlockingAnalysis {
    fn default() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            validations: AtomicUsize::new(0),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            fail_after_release: false,
        }
    }
}

impl BlockingAnalysis {
    pub(super) fn failing() -> Self {
        Self {
            fail_after_release: true,
            ..Self::default()
        }
    }
}

#[async_trait]
impl crate::AnalysisPort for BlockingAnalysis {
    async fn validate_input(
        &self,
        demo: DemoRecord,
        cancellation: AnalysisCancellation,
    ) -> Result<AnalysisInputFingerprint, DomainError> {
        ensure_not_cancelled(&cancellation)?;
        self.validations.fetch_add(1, Ordering::SeqCst);
        Ok(AnalysisInputFingerprint {
            sha256: demo.content_sha256.unwrap(),
            size: demo.file_size,
        })
    }

    async fn analyze(
        &self,
        demo: DemoRecord,
        progress: Arc<dyn AnalysisProgressReporter>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        progress.parser_started().await?;
        self.entered.notify_one();
        tokio::select! {
            () = self.release.notified() => {}
            () = cancellation.cancelled() => {
                return Err(DomainError::Conflict("analysis_cancelled_by_user".to_owned()));
            }
        }
        if self.fail_after_release {
            return Err(DomainError::Internal(
                "parser failed after acceptance".to_owned(),
            ));
        }
        Ok(MatchAnalysis {
            demo_id: demo.id,
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 1.0,
            verified_total_ticks: None,
            teams: Vec::new(),
            players: Vec::new(),
            rounds: Vec::new(),
            highlights: Vec::new(),
        })
    }

    async fn replay(&self, _: DemoRecord) -> Result<crate::ReplayPayload, DomainError> {
        unreachable!()
    }
    async fn replay_from_run(&self, run_id: Uuid) -> Result<crate::ReplayPayload, DomainError> {
        Ok(crate::ReplayPayload {
            he_detonations: Vec::new(),
            bullet_traces: Vec::new(),
            hurt_events: Vec::new(),
            death_events: Vec::new(),
            grenade_throw_events: Vec::new(),
            frames: vec![vibe_cs_domain::ReplayFrame {
                tick: 100,
                players: Vec::new(),
                projectiles: Vec::new(),
                weapon_fires: Vec::new(),
                bomb: None,
            }],
            fidelity: vibe_cs_domain::ReplayFidelityMetadata {
                dynamic_props: None,
                mode: vibe_cs_domain::ReplayFidelityMode::EntitySnapshots,
                tick_rate: 64.0,
                frame_count: 1,
                positioned_event_count: 0,
                start_tick: 100,
                end_tick: 100,
            },
            cache: crate::ReplayCacheMetadata {
                state: crate::ReplayCacheState::Generated,
                key: Some(run_id.to_string()),
                bytes: 0,
                generated_at: None,
                repaired: false,
                reason: None,
            },
        })
    }

    async fn replay_round(
        &self,
        run_id: Uuid,
        round: u32,
    ) -> Result<vibe_cs_domain::RoundReplayArtifact, DomainError> {
        Ok(round_replay_artifact(run_id, round))
    }
    async fn heatmap(&self, _: DemoRecord) -> Result<Vec<HeatPoint>, DomainError> {
        unreachable!()
    }
    async fn replay_cache_status(&self) -> Result<crate::ReplayCacheStatus, DomainError> {
        unreachable!()
    }
    async fn clear_replay_cache(&self) -> Result<crate::ReplayCacheCleanup, DomainError> {
        unreachable!()
    }
}

pub(super) fn demo() -> DemoRecord {
    let now = Utc::now();
    DemoRecord {
        id: Uuid::new_v4(),
        path: "C:/matches/current.dem".to_owned(),
        file_name: "current.dem".to_owned(),
        display_name: "Current".to_owned(),
        source: "local".to_owned(),
        status: DemoStatus::Discovered,
        map_name: None,
        match_date: None,
        duration_seconds: None,
        total_rounds: None,
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: Vec::new(),
        remark: String::new(),
        content_sha256: Some("a".repeat(64)),
        file_size: 512,
        created_at: now,
        updated_at: now,
    }
}

pub(super) fn round_replay_artifact(
    run_id: Uuid,
    round: u32,
) -> vibe_cs_domain::RoundReplayArtifact {
    vibe_cs_domain::RoundReplayArtifact {
        dynamic_props: vec![vibe_cs_domain::ReplayDynamicProp {
            id: 17,
            kind: vibe_cs_domain::ReplayDynamicPropKind::Breakable,
            spawn_origin: [1.0, 2.0, 3.0],
            spawn_angles: [0.0; 3],
            name: None,
            states: vec![vibe_cs_domain::ReplayDynamicPropState {
                tick: 100,
                intact: false,
                angles: [0.0; 3],
                interpolate: false,
            }],
        }],
        he_detonations: Vec::new(),
        bullet_traces: Vec::new(),
        hurt_events: Vec::new(),
        death_events: Vec::new(),
        grenade_throw_events: Vec::new(),
        metadata: vibe_cs_domain::RoundReplayMetadata {
            producer_run_id: run_id,
            demo_id: Uuid::new_v4(),
            input_sha256: "a".repeat(64),
            input_size: 1,
            round,
            start_tick: 100,
            end_tick: 100,
            tick_rate: 64.0,
            sampling_contract_version: 3,
            sample_interval_ticks: 16,
            requested_tick_count: 1,
            accepted_tick_count: 1,
            event_tick_count: 0,
            freeze_end_tick: Some(100),
            players_per_frame: 10,
            fields: vibe_cs_domain::RoundReplayFields {
                pitch: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                position: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                yaw: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                health: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                armor: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                life_state: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                money: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                current_equipment_value: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                round_start_equipment_value: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                has_helmet: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                active_weapon_name: vibe_cs_domain::RoundReplayFieldAvailability::Nullable,
            },
        },
        frames: vec![vibe_cs_domain::RoundReplayFrame {
            projectiles: Vec::new(),
            weapon_fires: Vec::new(),
            bomb: None,
            tick: 100,
            players: Vec::new(),
        }],
    }
}

pub(super) async fn wait_for_terminal(
    storage: &vibe_cs_storage::Storage,
    run_id: Uuid,
) -> AnalysisRunDetail {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let detail = storage.get_analysis_run(run_id).await.unwrap().unwrap();
            if detail.run.status.is_terminal() {
                return detail;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("analysis terminal state")
}
