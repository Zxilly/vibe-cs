use chrono::Utc;
use rusqlite::{Transaction, params};
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisRun, AnalysisRunDetail, AnalysisRunEvent, AnalysisRunEventCode, AnalysisRunStage,
    AnalysisRunStatus,
};

use crate::repository::{decode, encode, get_document, sql_u64};
use crate::{Result, StorageError};

pub(super) fn analysis_run_detail(
    connection: &rusqlite::Connection,
    run_id: Uuid,
) -> Result<Option<AnalysisRunDetail>> {
    let Some(run) = get_document::<AnalysisRun>(connection, "analysis_runs", run_id)? else {
        return Ok(None);
    };
    let mut statement = connection.prepare(
        "SELECT document_json FROM analysis_run_events \
         WHERE run_id = ?1 ORDER BY sequence ASC",
    )?;
    let documents = statement
        .query_map([run_id.to_string()], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let events = documents
        .into_iter()
        .map(|document| decode(&document))
        .collect::<Result<Vec<_>>>()?;
    let result_available = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM analyses \
         WHERE producer_run_id = ?1 AND demo_id = ?2)",
        params![run.id.to_string(), run.demo_id.to_string()],
        |row| row.get::<_, bool>(0),
    )?;
    Ok(Some(AnalysisRunDetail {
        run,
        events,
        result_available,
    }))
}

pub(super) fn canonical_sha256(value: Option<&str>) -> Result<String> {
    let value = value.ok_or_else(|| {
        StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
            "Demo has no durable SHA-256 fingerprint".to_owned(),
        ))
    })?;
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
            "Demo SHA-256 fingerprint is invalid".to_owned(),
        )));
    }
    Ok(value.to_ascii_lowercase())
}

pub(super) fn bounded_terminal_detail(value: &str, fallback: &'static str) -> String {
    let trimmed = value.trim();
    let value = if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    };
    value
        .chars()
        .take(vibe_cs_domain::MAX_ANALYSIS_RUN_DETAIL_CHARS)
        .collect()
}

pub(super) fn transition_analysis_run(
    transaction: &Transaction<'_>,
    run: &mut AnalysisRun,
    event_code: AnalysisRunEventCode,
    detail: Option<String>,
) -> Result<()> {
    let stage = event_code.stage();
    if !run.stage.can_transition_to(stage) {
        return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
            format!(
                "analysis run cannot transition from {:?} to {stage:?}",
                run.stage
            ),
        )));
    }
    let detail = detail.map(|value| value.chars().take(2_000).collect::<String>());
    let mut sequence = transaction.query_row(
        "SELECT COUNT(*) FROM analysis_run_events WHERE run_id = ?1",
        [run.id.to_string()],
        |row| row.get::<_, u32>(0),
    )?;
    let terminal = stage.status().is_terminal();
    if !terminal && sequence >= vibe_cs_domain::MAX_ANALYSIS_RUN_EVENTS - 1 {
        return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
            "analysis run event limit reserved its terminal event".to_owned(),
        )));
    }
    if terminal && sequence >= vibe_cs_domain::MAX_ANALYSIS_RUN_EVENTS {
        let terminal_sequence = vibe_cs_domain::MAX_ANALYSIS_RUN_EVENTS - 1;
        let removed = transaction.execute(
            "DELETE FROM analysis_run_events \
             WHERE run_id = ?1 AND sequence = ?2 \
               AND stage NOT IN ('completed', 'failed', 'interrupted', 'cancelled')",
            params![run.id.to_string(), terminal_sequence],
        )?;
        if removed != 1 {
            return Err(StorageError::Domain(vibe_cs_domain::DomainError::Conflict(
                "analysis run event capacity has no replaceable non-terminal event".to_owned(),
            )));
        }
        sequence = terminal_sequence;
    }
    let now = Utc::now();
    run.stage = stage;
    run.status = stage.status();
    run.updated_at = now;
    if matches!(
        stage,
        AnalysisRunStage::Failed | AnalysisRunStage::Interrupted
    ) {
        run.error.clone_from(&detail);
    }
    let updated = transaction.execute(
        "UPDATE analysis_runs SET input_sha256 = ?1, input_size = ?2, status = ?3, \
         stage = ?4, error = ?5, updated_at = ?6, document_json = ?7 WHERE id = ?8",
        params![
            run.input_sha256,
            run.input_size.map(sql_u64).transpose()?,
            analysis_run_status(run.status),
            analysis_run_stage(run.stage),
            run.error,
            run.updated_at.to_rfc3339(),
            encode(run)?,
            run.id.to_string(),
        ],
    )?;
    if updated != 1 {
        return Err(StorageError::ActivityProjection(
            "analysis run transition lost its authoritative row".to_owned(),
        ));
    }
    put_analysis_run_event_row(
        transaction,
        &AnalysisRunEvent {
            run_id: run.id,
            sequence,
            stage,
            message_code: event_code,
            detail,
            created_at: now,
        },
    )
}

pub(super) fn put_analysis_run_row(transaction: &Transaction<'_>, run: &AnalysisRun) -> Result<()> {
    transaction.execute(
        "INSERT INTO analysis_runs(\
             id, demo_id, input_sha256, input_size, status, stage, error, created_at, updated_at, document_json\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            run.id.to_string(),
            run.demo_id.to_string(),
            run.input_sha256,
            run.input_size.map(sql_u64).transpose()?,
            analysis_run_status(run.status),
            analysis_run_stage(run.stage),
            run.error,
            run.created_at.to_rfc3339(),
            run.updated_at.to_rfc3339(),
            encode(run)?,
        ],
    )?;
    Ok(())
}

pub(super) fn put_analysis_run_event_row(
    transaction: &Transaction<'_>,
    event: &AnalysisRunEvent,
) -> Result<()> {
    transaction.execute(
        "INSERT INTO analysis_run_events(\
             run_id, sequence, stage, message_code, detail, created_at, document_json\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            event.run_id.to_string(),
            event.sequence,
            analysis_run_stage(event.stage),
            analysis_run_event_code(event.message_code),
            event.detail,
            event.created_at.to_rfc3339(),
            encode(event)?,
        ],
    )?;
    Ok(())
}

const fn analysis_run_status(status: AnalysisRunStatus) -> &'static str {
    match status {
        AnalysisRunStatus::Queued => "queued",
        AnalysisRunStatus::Running => "running",
        AnalysisRunStatus::Completed => "completed",
        AnalysisRunStatus::Failed => "failed",
        AnalysisRunStatus::Interrupted => "interrupted",
        AnalysisRunStatus::Cancelled => "cancelled",
    }
}

const fn analysis_run_stage(stage: AnalysisRunStage) -> &'static str {
    match stage {
        AnalysisRunStage::ValidatingInput => "validating_input",
        AnalysisRunStage::ParserQueued => "parser_queued",
        AnalysisRunStage::ParserRunning => "parser_running",
        AnalysisRunStage::VerifyingInputAfterParse => "verifying_input_after_parse",
        AnalysisRunStage::Projecting => "projecting",
        AnalysisRunStage::Completed => "completed",
        AnalysisRunStage::Failed => "failed",
        AnalysisRunStage::Interrupted => "interrupted",
        AnalysisRunStage::Cancelled => "cancelled",
    }
}

const fn analysis_run_event_code(code: AnalysisRunEventCode) -> &'static str {
    match code {
        AnalysisRunEventCode::InputValidationStarted => "input_validation_started",
        AnalysisRunEventCode::InputVerified => "input_verified",
        AnalysisRunEventCode::ParserStarted => "parser_started",
        AnalysisRunEventCode::InputRevalidationStarted => "input_revalidation_started",
        AnalysisRunEventCode::ProjectionStarted => "projection_started",
        AnalysisRunEventCode::Completed => "completed",
        AnalysisRunEventCode::Failed => "failed",
        AnalysisRunEventCode::Interrupted => "interrupted",
        AnalysisRunEventCode::Cancelled => "cancelled",
    }
}
