use chrono::Utc;
use rusqlite::{TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRun, AnalysisRunEventCode, AnalysisRunStage,
    AnalysisRunStatus, DemoRecord, DemoStatus, MatchAnalysis,
};

use super::helpers::{bounded_terminal_detail, canonical_sha256, transition_analysis_run};
use crate::repository::{Storage, decode, encode, get_document, lineups, players, put_demo_row};
use crate::{Result, StorageError};

impl Storage {
    pub async fn complete_analysis_run(
        &self,
        run_id: Uuid,
        mut analysis: MatchAnalysis,
        observed_source_fingerprint_after_parse: AnalysisInputFingerprint,
    ) -> Result<AnalysisRun> {
        let has_stable_team_continuity = analysis.normalize_team_continuity();
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut run = get_document::<AnalysisRun>(&transaction, "analysis_runs", run_id)?
                .ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                        "analysis run".to_owned(),
                    ))
                })?;
            if run.stage != AnalysisRunStage::Projecting || analysis.demo_id != run.demo_id {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "analysis result does not belong to the running attempt".to_owned(),
                )));
            }
            let expected_sha256 = canonical_sha256(run.input_sha256.as_deref())?;
            let observed_sha256 =
                canonical_sha256(Some(&observed_source_fingerprint_after_parse.sha256))?;
            if expected_sha256 != observed_sha256
                || run.input_size != Some(observed_source_fingerprint_after_parse.size)
            {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "analysis input changed while the parser was running".to_owned(),
                )));
            }
            let Some(mut demo) = get_document::<DemoRecord>(&transaction, "demos", run.demo_id)?
            else {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                    "demo".to_owned(),
                )));
            };
            if demo.status != DemoStatus::Analyzing {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "analysis attempt no longer owns the Demo lifecycle".to_owned(),
                )));
            }
            if canonical_sha256(demo.content_sha256.as_deref())? != observed_sha256
                || demo.file_size != observed_source_fingerprint_after_parse.size
            {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "analysis input no longer matches the current Demo record".to_owned(),
                )));
            }
            players::validate_player_match_projection(&analysis)?;

            let total_rounds = u32::try_from(analysis.rounds.len()).map_err(|_| {
                StorageError::IntegerOutOfRange(
                    u64::try_from(analysis.rounds.len()).unwrap_or(u64::MAX),
                )
            })?;
            demo.status = DemoStatus::Ready;
            demo.map_name = Some(analysis.map_name.clone());
            demo.duration_seconds = Some(analysis.duration_seconds);
            demo.total_rounds = Some(total_rounds);
            demo.player_names = analysis
                .players
                .iter()
                .map(|player| player.name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            demo.player_names.sort();
            demo.player_names.dedup();
            demo.player_names
                .truncate(vibe_cs_domain::MAX_DEMO_PLAYER_SUMMARY_NAMES);
            if has_stable_team_continuity {
                demo.team_a_name = analysis.teams.first().map(|team| team.name.clone());
                demo.team_b_name = analysis.teams.get(1).map(|team| team.name.clone());
                demo.team_a_score = analysis.teams.first().map(|team| team.score);
                demo.team_b_score = analysis.teams.get(1).map(|team| team.score);
            } else {
                demo.team_a_name = None;
                demo.team_b_name = None;
                demo.team_a_score = None;
                demo.team_b_score = None;
            }
            let completed_at = Utc::now();
            demo.updated_at = completed_at;
            transition_analysis_run(
                &transaction,
                &mut run,
                AnalysisRunEventCode::Completed,
                None,
            )?;
            transaction.execute(
                "INSERT INTO analyses(\
                    demo_id, producer_run_id, producer_status, document_json, updated_at\
                 ) VALUES (?1, ?2, 'completed', ?3, ?4)\
                 ON CONFLICT(demo_id) DO UPDATE SET \
                    producer_run_id = excluded.producer_run_id, \
                    producer_status = excluded.producer_status, \
                    document_json = excluded.document_json, \
                    updated_at = excluded.updated_at",
                params![
                    analysis.demo_id.to_string(),
                    run.id.to_string(),
                    encode(&analysis)?,
                    completed_at.to_rfc3339(),
                ],
            )?;
            players::replace_player_match_projection(
                &transaction,
                &analysis,
                &completed_at.to_rfc3339(),
            )?;
            lineups::replace_lineup_projection(
                &transaction,
                &analysis,
                &completed_at.to_rfc3339(),
            )?;
            put_demo_row(&transaction, &demo)?;
            transaction.commit()?;
            Ok(run)
        })
        .await
    }

    /// Terminalises a run as failed.
    ///
    /// `code` is the caller's classification, not something derivable here: by
    /// the time a failure reaches storage it is a string, and the error type
    /// that could have been classified — a `DomainError`, a parser failure, a
    /// write that ran out of disk — is three frames up.
    pub async fn fail_analysis_run(
        &self,
        run_id: Uuid,
        error: String,
        code: vibe_cs_domain::JobFailureCode,
    ) -> Result<AnalysisRun> {
        let error = bounded_terminal_detail(&error, "analysis failed");
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut run = get_document::<AnalysisRun>(&transaction, "analysis_runs", run_id)?
                .ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                        "analysis run".to_owned(),
                    ))
                })?;
            run.error_code = Some(code);
            transition_analysis_run(
                &transaction,
                &mut run,
                AnalysisRunEventCode::Failed,
                Some(error),
            )?;
            let mut demo = get_document::<DemoRecord>(&transaction, "demos", run.demo_id)?
                .ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::NotFound("demo".to_owned()))
                })?;
            if demo.status == DemoStatus::Analyzing {
                demo.status = DemoStatus::Failed;
                demo.updated_at = run.updated_at;
                put_demo_row(&transaction, &demo)?;
            }
            transaction.commit()?;
            Ok(run)
        })
        .await
    }

    pub async fn cancel_analysis_run(&self, run_id: Uuid) -> Result<AnalysisRun> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut run = get_document::<AnalysisRun>(&transaction, "analysis_runs", run_id)?
                .ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                        "analysis run".to_owned(),
                    ))
                })?;
            if run.status == AnalysisRunStatus::Cancelled {
                transaction.commit()?;
                return Ok(run);
            }
            transition_analysis_run(
                &transaction,
                &mut run,
                AnalysisRunEventCode::Cancelled,
                Some("analysis_cancelled_by_user".to_owned()),
            )?;
            let mut demo = get_document::<DemoRecord>(&transaction, "demos", run.demo_id)?
                .ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::NotFound("demo".to_owned()))
                })?;
            if demo.status == DemoStatus::Analyzing {
                demo.status = DemoStatus::Discovered;
                demo.updated_at = run.updated_at;
                put_demo_row(&transaction, &demo)?;
            }
            transaction.commit()?;
            Ok(run)
        })
        .await
    }

    pub async fn recover_orphaned_analysis_runs(&self) -> Result<u64> {
        self.run(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let documents = {
                let mut statement = transaction.prepare(
                    "SELECT document_json FROM analysis_runs \
                     WHERE status IN ('queued', 'running') ORDER BY created_at ASC, id ASC",
                )?;
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut runs = documents
                .into_iter()
                .map(|document| decode::<AnalysisRun>(&document))
                .collect::<Result<Vec<_>>>()?;
            for run in &mut runs {
                transition_analysis_run(
                    &transaction,
                    run,
                    AnalysisRunEventCode::Interrupted,
                    Some("analysis_interrupted_by_restart".to_owned()),
                )?;
                let mut demo = get_document::<DemoRecord>(&transaction, "demos", run.demo_id)?
                    .ok_or_else(|| {
                        StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                            "demo".to_owned(),
                        ))
                    })?;
                if demo.status == DemoStatus::Analyzing {
                    demo.status = DemoStatus::Failed;
                    demo.updated_at = run.updated_at;
                    put_demo_row(&transaction, &demo)?;
                }
            }
            transaction.commit()?;
            u64::try_from(runs.len()).map_err(|_| StorageError::IntegerOutOfRange(u64::MAX))
        })
        .await
    }

    /// Terminalizes demo lifecycle work that has no durable owner after startup.
    ///
    /// An active analysis run owns its `Analyzing` demo and is deliberately left
    /// alone here. Callers recover durable analysis runs first, then invoke this
    /// recovery for import/indexing work and legacy ownerless `Analyzing` rows.
    pub async fn recover_orphaned_demo_processing(&self) -> Result<u64> {
        self.run(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut demos = {
                let mut statement = transaction.prepare(
                    "SELECT demo.document_json FROM demos AS demo \
                     WHERE demo.status = 'indexing' \
                        OR (demo.status = 'analyzing' AND NOT EXISTS (\
                            SELECT 1 FROM analysis_runs AS run \
                            WHERE run.demo_id = demo.id \
                              AND run.status IN ('queued', 'running')\
                        ))",
                )?;
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let recovered = u64::try_from(demos.len())
                .map_err(|_| StorageError::IntegerOutOfRange(u64::MAX))?;
            let now = Utc::now();
            for document in demos.drain(..) {
                let mut demo = decode::<DemoRecord>(&document)?;
                demo.status = DemoStatus::Failed;
                demo.updated_at = now;
                put_demo_row(&transaction, &demo)?;
            }
            transaction.commit()?;
            Ok(recovered)
        })
        .await
    }

    pub(super) async fn transition_analysis_run(
        &self,
        run_id: Uuid,
        event_code: AnalysisRunEventCode,
        detail: Option<String>,
    ) -> Result<AnalysisRun> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut run = get_document::<AnalysisRun>(&transaction, "analysis_runs", run_id)?
                .ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                        "analysis run".to_owned(),
                    ))
                })?;
            transition_analysis_run(&transaction, &mut run, event_code, detail)?;
            transaction.commit()?;
            Ok(run)
        })
        .await
    }
}
