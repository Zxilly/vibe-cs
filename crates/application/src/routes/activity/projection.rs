use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisRun, AnalysisRunStatus, JobStatus, MatchDownloadJob, MatchDownloadStatus, RecordingJob,
};
use vibe_cs_storage::{ActivitySource, ExportJobRecord};

use super::types::{
    ActivityAction, ActivityFailure, ActivityItem, ActivityKind, ActivityStatus, ActivityUnit,
};

pub(super) fn activity_item(
    source: ActivitySource,
    retry_account: Option<&str>,
    materializing: &std::collections::HashSet<Uuid>,
) -> ActivityItem {
    match source {
        ActivitySource::Recording {
            job,
            retryable,
            project_id,
        } => {
            let mut item = recording_activity(&job, retryable, project_id);
            if job.status == JobStatus::Completed && project_id.is_some() {
                item.attaching_takes = Some(materializing.contains(&job.id));
            }
            item
        }
        ActivitySource::Export {
            record,
            project_name,
        } => export_activity(record, &project_name),
        ActivitySource::Download {
            job,
            retryable,
            owner_steam_id,
        } => download_activity(
            job,
            retryable
                && retry_account
                    .is_some_and(|steam_id| owner_steam_id.as_deref() == Some(steam_id)),
        ),
        ActivitySource::Analysis {
            run,
            demo,
            retryable,
            result_available,
        } => analysis_activity(run, demo.display_name, retryable, result_available),
    }
}

pub(super) fn recording_activity(
    job: &RecordingJob,
    retryable: bool,
    project_id: Option<Uuid>,
) -> ActivityItem {
    let message = (!job.message.trim().is_empty())
        .then(|| crate::sanitize_verbatim_paths(job.message.trim()));
    let completed_units = message.as_deref().and_then(recording_stage_ordinal);
    let error = (job.status == JobStatus::Failed)
        .then(|| message.clone())
        .flatten();
    let mut available_actions = Vec::with_capacity(2);
    if !job.status.is_terminal() {
        available_actions.push(ActivityAction::Cancel);
    } else if retryable {
        available_actions.push(ActivityAction::RetryRecording);
    }
    available_actions.push(ActivityAction::OpenOutputs);
    ActivityItem {
        id: format!("recording:{}", job.id),
        kind: ActivityKind::Recording,
        subtype: None,
        job_id: Some(job.id.to_string()),
        context_id: job.items.first().map(|item| item.demo_id.to_string()),
        project_id: project_id.map(|id| id.to_string()),
        subject: job.items.first().map(|item| item.title.clone()),
        status: job_status(job.status),
        attaching_takes: None,
        stage: message,
        // Recording progress is a verified five-stage ordinal. It is not an
        // elapsed-time percentage and must not be rendered as one.
        progress_percent: None,
        completed_units,
        total_units: completed_units.map(|_| 5),
        unit: completed_units.map(|_| ActivityUnit::Stages),
        error,
        failure: ActivityFailure::of(job.error_code),
        created_at: job.created_at,
        updated_at: job.updated_at,
        available_actions,
    }
}

fn recording_stage_ordinal(stage: &str) -> Option<u64> {
    match stage {
        "recording.stage.launching" => Some(1),
        "recording.stage.seeking" => Some(2),
        "recording.stage.capturing" => Some(3),
        "recording.stage.stabilizing" => Some(4),
        "recording.stage.encoding" => Some(5),
        _ => None,
    }
}

/// An export is titled by the work it belongs to — 「作品名 · r12」 — never by
/// its output path: the path is a detail the export job record still carries,
/// and every export of one Project would otherwise share one truncated title.
fn export_activity(record: ExportJobRecord, project_name: &str) -> ActivityItem {
    let kind = record.kind;
    let job = record.job;
    let mut available_actions = Vec::with_capacity(2);
    if !job.status.is_terminal() {
        available_actions.push(ActivityAction::Cancel);
    }
    if kind == "project" {
        available_actions.push(ActivityAction::OpenOutputs);
    }
    ActivityItem {
        id: format!("export:{}", job.id),
        kind: ActivityKind::Export,
        subtype: Some(kind),
        job_id: Some(job.id.to_string()),
        context_id: Some(job.project_id.to_string()),
        project_id: Some(job.project_id.to_string()),
        subject: Some(format!("{project_name} · r{}", job.project_revision)),
        status: job_status(job.status),
        attaching_takes: None,
        stage: None,
        progress_percent: trustworthy_percent(job.progress),
        completed_units: None,
        total_units: None,
        unit: None,
        failure: ActivityFailure::of(job.error_code),
        error: job.error.as_deref().map(crate::sanitize_verbatim_paths),
        created_at: job.created_at,
        updated_at: job.updated_at,
        available_actions,
    }
}

fn download_activity(job: MatchDownloadJob, retryable: bool) -> ActivityItem {
    let mut available_actions = Vec::with_capacity(2);
    if !job.status.is_terminal() {
        available_actions.push(ActivityAction::Cancel);
    } else if retryable
        && matches!(
            job.status,
            MatchDownloadStatus::Failed | MatchDownloadStatus::Cancelled
        )
    {
        available_actions.push(ActivityAction::RetryDownload);
    }
    available_actions.push(ActivityAction::OpenMatchHistory);
    let progress_percent = job
        .total_bytes
        .filter(|total| *total > 0)
        .and_then(|total| rounded_integer_percent(job.downloaded_bytes.min(total), total));
    ActivityItem {
        id: format!("download:{}", job.id),
        kind: ActivityKind::Download,
        subtype: None,
        job_id: Some(job.id.to_string()),
        context_id: Some(job.match_record_id.clone()),
        project_id: None,
        subject: Some(job.match_record_id),
        status: match_download_status(job.status),
        attaching_takes: None,
        stage: None,
        progress_percent,
        completed_units: Some(job.downloaded_bytes),
        total_units: job.total_bytes,
        unit: Some(ActivityUnit::Bytes),
        failure: ActivityFailure::of(job.error_code),
        error: job.error.as_deref().map(crate::sanitize_verbatim_paths),
        created_at: job.created_at,
        updated_at: job.updated_at,
        available_actions,
    }
}

pub(super) fn analysis_activity(
    run: AnalysisRun,
    subject: String,
    retryable: bool,
    result_available: bool,
) -> ActivityItem {
    let mut available_actions = Vec::with_capacity(2);
    if !run.status.is_terminal() {
        available_actions.push(ActivityAction::Cancel);
    } else if retryable {
        available_actions.push(ActivityAction::RetryAnalysis);
    } else if run.status == AnalysisRunStatus::Completed && result_available {
        available_actions.push(ActivityAction::OpenAnalysis);
    }
    available_actions.push(ActivityAction::OpenLibrary);
    ActivityItem {
        id: format!("analysis:{}", run.id),
        kind: ActivityKind::Analysis,
        subtype: None,
        job_id: Some(run.id.to_string()),
        context_id: Some(run.demo_id.to_string()),
        project_id: None,
        subject: Some(subject),
        status: analysis_run_status(run.status),
        attaching_takes: None,
        stage: Some(analysis_run_stage(run.stage).to_owned()),
        progress_percent: None,
        completed_units: None,
        total_units: None,
        unit: None,
        failure: ActivityFailure::of(run.error_code),
        error: run
            .error
            .map(|error| crate::sanitize_verbatim_paths(&error)),
        created_at: run.created_at,
        updated_at: run.updated_at,
        available_actions,
    }
}

fn trustworthy_percent(progress: f64) -> Option<u8> {
    if !progress.is_finite() || !(0.0..=1.0).contains(&progress) {
        return None;
    }
    let rounded = (progress * 100.0).round();
    (0_u8..=100).find(|percent| (f64::from(*percent) - rounded).abs() < f64::EPSILON)
}

fn rounded_integer_percent(completed: u64, total: u64) -> Option<u8> {
    let total = u128::from(total);
    let rounded = (u128::from(completed) * 100 + total / 2) / total;
    u8::try_from(rounded).ok()
}

const fn job_status(status: JobStatus) -> ActivityStatus {
    match status {
        JobStatus::Queued => ActivityStatus::Queued,
        JobStatus::Preparing => ActivityStatus::Preparing,
        JobStatus::Running => ActivityStatus::Running,
        JobStatus::Cancelling => ActivityStatus::Cancelling,
        JobStatus::Completed => ActivityStatus::Completed,
        JobStatus::Failed => ActivityStatus::Failed,
        JobStatus::Cancelled => ActivityStatus::Cancelled,
    }
}

const fn match_download_status(status: MatchDownloadStatus) -> ActivityStatus {
    match status {
        MatchDownloadStatus::Queued => ActivityStatus::Queued,
        MatchDownloadStatus::Downloading => ActivityStatus::Downloading,
        MatchDownloadStatus::Decompressing => ActivityStatus::Decompressing,
        MatchDownloadStatus::Importing => ActivityStatus::Importing,
        MatchDownloadStatus::Completed => ActivityStatus::Completed,
        MatchDownloadStatus::Cancelling => ActivityStatus::Cancelling,
        MatchDownloadStatus::Cancelled => ActivityStatus::Cancelled,
        MatchDownloadStatus::Failed => ActivityStatus::Failed,
    }
}

const fn analysis_run_status(status: AnalysisRunStatus) -> ActivityStatus {
    match status {
        AnalysisRunStatus::Queued => ActivityStatus::Queued,
        AnalysisRunStatus::Running => ActivityStatus::Running,
        AnalysisRunStatus::Completed => ActivityStatus::Completed,
        AnalysisRunStatus::Failed | AnalysisRunStatus::Interrupted => ActivityStatus::Failed,
        AnalysisRunStatus::Cancelled => ActivityStatus::Cancelled,
    }
}

const fn analysis_run_stage(stage: vibe_cs_domain::AnalysisRunStage) -> &'static str {
    match stage {
        vibe_cs_domain::AnalysisRunStage::ValidatingInput => "validating_input",
        vibe_cs_domain::AnalysisRunStage::ParserQueued => "parser_queued",
        vibe_cs_domain::AnalysisRunStage::ParserRunning => "parser_running",
        vibe_cs_domain::AnalysisRunStage::VerifyingInputAfterParse => "verifying_input_after_parse",
        vibe_cs_domain::AnalysisRunStage::Projecting => "projecting",
        vibe_cs_domain::AnalysisRunStage::Completed => "completed",
        vibe_cs_domain::AnalysisRunStage::Failed => "failed",
        vibe_cs_domain::AnalysisRunStage::Interrupted => "interrupted",
        vibe_cs_domain::AnalysisRunStage::Cancelled => "cancelled",
    }
}
