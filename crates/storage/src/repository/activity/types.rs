use vibe_cs_domain::{AnalysisRun, DemoRecord, MatchDownloadJob, RecordingJob};

use crate::repository::{ExportJobRecord, decode};
use crate::{Result, StorageError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    Recording,
    Export,
    Download,
    Analysis,
}

impl ActivityKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Recording => "recording",
            Self::Export => "export",
            Self::Download => "download",
            Self::Analysis => "analysis",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityState {
    Active,
    Failed,
    Completed,
    Cancelled,
}

impl ActivityState {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityQuery {
    pub project_id: Option<uuid::Uuid>,
    pub search: Option<String>,
    pub kind: Option<ActivityKind>,
    pub state: Option<ActivityState>,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActivitySource {
    Recording {
        job: RecordingJob,
        retryable: bool,
        /// The Project this run records for, from `project_recording_runs` —
        /// the same binding the Project feed filters on and the retry plan
        /// re-binds to. `None` for a run that no Project owns.
        project_id: Option<uuid::Uuid>,
    },
    Export {
        record: ExportJobRecord,
        /// The owning Project's current name, joined at read time so the feed
        /// can title an export by the work it belongs to rather than by its
        /// output path.
        project_name: String,
    },
    Download {
        job: MatchDownloadJob,
        retryable: bool,
        owner_steam_id: Option<String>,
    },
    Analysis {
        run: AnalysisRun,
        demo: Box<DemoRecord>,
        retryable: bool,
        result_available: bool,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActivitySummary {
    pub total: u64,
    pub active: u64,
    pub failed: u64,
    pub completed: u64,
    pub cancelled: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivityPage {
    pub items: Vec<ActivitySource>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub summary: ActivitySummary,
}

#[derive(Debug)]
pub(super) struct PersistedActivity {
    pub(super) source_kind: String,
    pub(super) source_id: String,
    pub(super) document: String,
    pub(super) retryable: bool,
    pub(super) owner_steam_id: Option<String>,
    pub(super) project_id: Option<String>,
    pub(super) result_available: bool,
}

#[derive(serde::Deserialize)]
struct AnalysisActivityDocument {
    run: AnalysisRun,
    demo: DemoRecord,
}

#[derive(serde::Deserialize)]
struct ExportActivityDocument {
    record: ExportJobRecord,
    project_name: String,
}

pub(super) fn decode_persisted_activity(persisted: PersistedActivity) -> Result<ActivitySource> {
    match persisted.source_kind.as_str() {
        "recording" => {
            let project_id = persisted
                .project_id
                .as_deref()
                .map(|id| {
                    uuid::Uuid::parse_str(id).map_err(|_| {
                        StorageError::ActivityProjection(format!(
                            "recording activity has an invalid owning Project id {id:?}"
                        ))
                    })
                })
                .transpose()?;
            decode(&persisted.document).map(|job: RecordingJob| {
                let retryable = persisted.retryable && job.retryable_suffix().is_ok();
                ActivitySource::Recording {
                    job,
                    retryable,
                    project_id,
                }
            })
        }
        "export" => decode::<ExportActivityDocument>(&persisted.document).map(|document| {
            ActivitySource::Export {
                record: document.record,
                project_name: document.project_name,
            }
        }),
        "download" => decode(&persisted.document).map(|job| ActivitySource::Download {
            job,
            retryable: persisted.retryable,
            owner_steam_id: persisted.owner_steam_id,
        }),
        "analysis" => decode::<AnalysisActivityDocument>(&persisted.document).map(|document| {
            ActivitySource::Analysis {
                run: document.run,
                demo: Box::new(document.demo),
                retryable: persisted.retryable,
                result_available: persisted.result_available,
            }
        }),
        value => Err(StorageError::ActivityProjection(format!(
            "unknown activity source kind {value:?}"
        ))),
    }
}
