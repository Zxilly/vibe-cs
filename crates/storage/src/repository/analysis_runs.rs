mod helpers;
mod transitions;

#[cfg(test)]
mod tests;

use chrono::Utc;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRun, AnalysisRunDetail, AnalysisRunEvent,
    AnalysisRunEventCode, AnalysisRunStage, AnalysisRunStatus, DemoRecord, DemoStatus,
    MatchAnalysis,
};

use self::helpers::{
    analysis_run_detail, canonical_sha256, put_analysis_run_event_row, put_analysis_run_row,
    transition_analysis_run,
};
use super::{Storage, decode, get_document, put_demo_row};
use crate::{Result, StorageError};

#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisRunClaim {
    pub run: AnalysisRun,
    pub demo: DemoRecord,
    pub created: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisReplaySource {
    pub run: AnalysisRun,
    pub demo: DemoRecord,
    pub analysis: MatchAnalysis,
    pub fingerprint: AnalysisInputFingerprint,
}

impl Storage {
    pub async fn start_analysis_run(&self, demo_id: Uuid) -> Result<AnalysisRunClaim> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut demo) = get_document::<DemoRecord>(&transaction, "demos", demo_id)? else {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                    "demo".to_owned(),
                )));
            };
            if demo.status == DemoStatus::Missing {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "restore and rescan the Demo before starting analysis".to_owned(),
                )));
            }
            if let Some(run) = transaction
                .query_row(
                    "SELECT document_json FROM analysis_runs \
                     WHERE demo_id = ?1 AND status IN ('queued', 'running') \
                     ORDER BY created_at DESC, id ASC LIMIT 1",
                    [demo_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|document| decode::<AnalysisRun>(&document))
                .transpose()?
            {
                transaction.commit()?;
                return Ok(AnalysisRunClaim {
                    run,
                    demo,
                    created: false,
                });
            }
            if matches!(demo.status, DemoStatus::Indexing | DemoStatus::Analyzing) {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "analysis cannot start from the Demo's current lifecycle state".to_owned(),
                )));
            }
            let existing_analysis = transaction
                .query_row(
                    "SELECT document_json FROM analyses WHERE demo_id = ?1",
                    [demo_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if existing_analysis
                .as_deref()
                .is_some_and(|document| decode::<MatchAnalysis>(document).is_ok())
            {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "demo analysis is already completed".to_owned(),
                )));
            }

            let now = Utc::now();
            let run = AnalysisRun {
                id: Uuid::new_v4(),
                demo_id,
                input_sha256: None,
                input_size: None,
                status: AnalysisRunStatus::Queued,
                stage: AnalysisRunStage::ValidatingInput,
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            };
            let event = AnalysisRunEvent {
                run_id: run.id,
                sequence: 0,
                stage: run.stage,
                message_code: AnalysisRunEventCode::InputValidationStarted,
                detail: None,
                created_at: now,
            };
            put_analysis_run_row(&transaction, &run)?;
            put_analysis_run_event_row(&transaction, &event)?;
            demo.status = DemoStatus::Analyzing;
            demo.updated_at = now;
            put_demo_row(&transaction, &demo)?;
            transaction.commit()?;
            Ok(AnalysisRunClaim {
                run,
                demo,
                created: true,
            })
        })
        .await
    }

    pub async fn get_analysis_run(&self, run_id: Uuid) -> Result<Option<AnalysisRunDetail>> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let detail = analysis_run_detail(&transaction, run_id)?;
            transaction.commit()?;
            Ok(detail)
        })
        .await
    }

    /// Returns only the result produced by this exact durable attempt.
    pub async fn get_analysis_for_run(&self, run_id: Uuid) -> Result<Option<MatchAnalysis>> {
        self.run(move |connection| {
            connection
                .query_row(
                    "SELECT analysis.document_json \
                     FROM analyses AS analysis \
                     INNER JOIN analysis_runs AS run \
                         ON run.id = analysis.producer_run_id \
                        AND run.demo_id = analysis.demo_id \
                     WHERE run.id = ?1",
                    [run_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|document| decode(&document))
                .transpose()
        })
        .await
    }

    /// Reads the exact completed producer, its result, and the current Demo in one snapshot.
    pub async fn get_analysis_replay_source(
        &self,
        run_id: Uuid,
    ) -> Result<Option<AnalysisReplaySource>> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let Some(run) = get_document::<AnalysisRun>(&transaction, "analysis_runs", run_id)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            if run.status != AnalysisRunStatus::Completed {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "round replay requires a completed analysis run".to_owned(),
                )));
            }
            let analysis = transaction
                .query_row(
                    "SELECT analysis.document_json FROM analyses AS analysis \
                     WHERE analysis.demo_id = ?1 AND analysis.producer_run_id = ?2",
                    params![run.demo_id.to_string(), run.id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|document| decode::<MatchAnalysis>(&document))
                .transpose()?
                .ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::DependencyUnavailable(
                        "analysis run result is no longer current".to_owned(),
                    ))
                })?;
            let demo = get_document::<DemoRecord>(&transaction, "demos", run.demo_id)?.ok_or_else(
                || {
                    StorageError::Domain(vibe_cs_domain::DomainError::DependencyUnavailable(
                        "analysis Demo is no longer available".to_owned(),
                    ))
                },
            )?;
            let fingerprint = AnalysisInputFingerprint {
                sha256: run.input_sha256.clone().ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::DependencyUnavailable(
                        "analysis run input fingerprint is unavailable".to_owned(),
                    ))
                })?,
                size: run.input_size.ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::DependencyUnavailable(
                        "analysis run input size is unavailable".to_owned(),
                    ))
                })?,
            };
            if analysis.demo_id != run.demo_id
                || demo.content_sha256.as_deref() != Some(fingerprint.sha256.as_str())
                || demo.file_size != fingerprint.size
            {
                return Err(StorageError::Domain(
                    vibe_cs_domain::DomainError::DependencyUnavailable(
                        "analysis replay source is no longer current".to_owned(),
                    ),
                ));
            }
            transaction.commit()?;
            Ok(Some(AnalysisReplaySource {
                run,
                demo,
                analysis,
                fingerprint,
            }))
        })
        .await
    }

    pub async fn list_analysis_runs(&self, demo_id: Uuid) -> Result<Vec<AnalysisRun>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM analysis_runs WHERE demo_id = ?1 \
                 ORDER BY created_at ASC, id ASC",
            )?;
            let documents = statement
                .query_map([demo_id.to_string()], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            documents
                .into_iter()
                .map(|document| decode(&document))
                .collect()
        })
        .await
    }

    pub async fn get_active_analysis_run(
        &self,
        demo_id: Uuid,
    ) -> Result<Option<AnalysisRunDetail>> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let run_id = transaction
                .query_row(
                    "SELECT id FROM analysis_runs \
                     WHERE demo_id = ?1 AND status IN ('queued', 'running') \
                     ORDER BY created_at DESC, id ASC LIMIT 1",
                    [demo_id.to_string()],
                    |row| {
                        let value = row.get::<_, String>(0)?;
                        Uuid::parse_str(&value).map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                0,
                                rusqlite::types::Type::Text,
                                Box::new(error),
                            )
                        })
                    },
                )
                .optional()?;
            let detail = run_id
                .map(|run_id| analysis_run_detail(&transaction, run_id))
                .transpose()?
                .flatten();
            transaction.commit()?;
            Ok(detail)
        })
        .await
    }

    pub async fn bind_analysis_run_input(
        &self,
        run_id: Uuid,
        fingerprint: AnalysisInputFingerprint,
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
            if run.stage != AnalysisRunStage::ValidatingInput {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "analysis run is not validating its input".to_owned(),
                )));
            }
            let demo = get_document::<DemoRecord>(&transaction, "demos", run.demo_id)?.ok_or_else(
                || StorageError::Domain(vibe_cs_domain::DomainError::NotFound("demo".to_owned())),
            )?;
            let expected_sha256 = canonical_sha256(demo.content_sha256.as_deref())?;
            let actual_sha256 = canonical_sha256(Some(&fingerprint.sha256))?;
            if expected_sha256 != actual_sha256 || demo.file_size != fingerprint.size {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                    "analysis input no longer matches the Demo fingerprint and size".to_owned(),
                )));
            }
            run.input_sha256 = Some(actual_sha256);
            run.input_size = Some(fingerprint.size);
            transition_analysis_run(
                &transaction,
                &mut run,
                AnalysisRunEventCode::InputVerified,
                None,
            )?;
            transaction.commit()?;
            Ok(run)
        })
        .await
    }

    pub async fn mark_analysis_parser_started(&self, run_id: Uuid) -> Result<AnalysisRun> {
        self.transition_analysis_run(run_id, AnalysisRunEventCode::ParserStarted, None)
            .await
    }

    pub async fn mark_analysis_projection_started(&self, run_id: Uuid) -> Result<AnalysisRun> {
        self.transition_analysis_run(run_id, AnalysisRunEventCode::ProjectionStarted, None)
            .await
    }

    pub async fn mark_analysis_input_revalidation_started(
        &self,
        run_id: Uuid,
    ) -> Result<AnalysisRun> {
        self.transition_analysis_run(run_id, AnalysisRunEventCode::InputRevalidationStarted, None)
            .await
    }
}
