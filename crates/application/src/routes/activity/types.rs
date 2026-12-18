use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::JobFailureCode;
use vibe_cs_storage::{ActivityKind as StoredActivityKind, ActivityState as StoredActivityState};

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct ActivityFeed {
    pub(super) items: Vec<ActivityItem>,
    pub(super) total: u64,
    pub(super) page: u32,
    pub(super) page_size: u32,
    pub(super) summary: ActivitySummary,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct ActivitySummary {
    pub(super) total: u64,
    pub(super) active: u64,
    pub(super) failed: u64,
    pub(super) completed: u64,
    pub(super) cancelled: u64,
}

#[derive(Debug, Default, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct ActivityQuery {
    #[ts(optional)]
    pub(super) project_id: Option<Uuid>,
    #[ts(optional)]
    pub(super) search: Option<String>,
    #[ts(optional)]
    pub(super) kind: Option<ActivityKindFilter>,
    #[ts(optional)]
    pub(super) state: Option<ActivityStateFilter>,
    #[ts(optional)]
    pub(super) page: Option<u32>,
    #[ts(optional)]
    pub(super) page_size: Option<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum ActivityKindFilter {
    Recording,
    Export,
    Download,
    Analysis,
}

impl ActivityKindFilter {
    pub(super) const fn stored(self) -> StoredActivityKind {
        match self {
            Self::Recording => StoredActivityKind::Recording,
            Self::Export => StoredActivityKind::Export,
            Self::Download => StoredActivityKind::Download,
            Self::Analysis => StoredActivityKind::Analysis,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum ActivityStateFilter {
    Active,
    Failed,
    Completed,
    Cancelled,
}

impl ActivityStateFilter {
    pub(super) const fn stored(self) -> StoredActivityState {
        match self {
            Self::Active => StoredActivityState::Active,
            Self::Failed => StoredActivityState::Failed,
            Self::Completed => StoredActivityState::Completed,
            Self::Cancelled => StoredActivityState::Cancelled,
        }
    }
}

/* ── response discriminators ──────────────────────────────────────────────────
 *
 * These four were `&'static str` written by `match` arms, so the generated
 * bindings said `string` and the web app kept its own union beside them with a
 * note that the server did not guarantee it. That note was accurate: adding an
 * arm here could not fail any check, and the client would have compared against
 * a set that no longer matched.
 *
 * The query side (`ActivityKindFilter`, `ActivityStateFilter`) was already
 * enums, which is the shape this brings the response side up to.
 */

/// Which pipeline produced the row.
///
/// The same four values as `ActivityKindFilter`, kept separate because that one
/// is the query and this is the answer: a filter may gain "all" without the
/// response gaining a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum ActivityKind {
    Recording,
    Export,
    Download,
    Analysis,
}

/// The row's state, flattened from the three pipelines' own status enums.
///
/// A superset: `queued` / `running` / `completed` / `failed` / `cancelled` are
/// shared, `preparing` and `cancelling` come from jobs, and the three transfer
/// states come from downloads. `AnalysisRunStatus::Interrupted` deliberately
/// arrives as `failed` — an interrupted run is a failed one from here, and the
/// distinction belongs to the analysis page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum ActivityStatus {
    Queued,
    Preparing,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Downloading,
    Decompressing,
    Importing,
}

/// What `completed_units` / `total_units` are counting on this row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum ActivityUnit {
    Stages,
    Bytes,
}

/// What the row offers, in the order it is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum ActivityAction {
    Cancel,
    RetryRecording,
    RetryDownload,
    RetryAnalysis,
    OpenOutputs,
    OpenMatchHistory,
    OpenAnalysis,
    OpenLibrary,
}

#[derive(Clone, Copy, Debug, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum ClearableActivityState {
    Failed,
    Completed,
    Cancelled,
}

impl ClearableActivityState {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Default, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct ClearActivitiesRequest {
    #[serde(default)]
    #[ts(optional)]
    pub(super) state: Option<ClearableActivityState>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct ClearActivitiesResponse {
    pub(super) cleared: u64,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct ActivityItem {
    pub(super) id: String,
    pub(super) kind: ActivityKind,
    pub(super) subtype: Option<String>,
    pub(super) job_id: Option<String>,
    pub(super) context_id: Option<String>,
    /// The Project that owns this record, when one does: an export's Project,
    /// or the Project a recording run was bound to in `project_recording_runs`.
    /// A recording's `context_id` names its Demo, so recovery that has to
    /// happen inside the Project needs this instead.
    pub(super) project_id: Option<String>,
    pub(super) subject: Option<String>,
    pub(super) status: ActivityStatus,
    /// Completed Project recordings can still be attaching their last Takes.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(super) attaching_takes: Option<bool>,
    pub(super) stage: Option<String>,
    pub(super) progress_percent: Option<u8>,
    pub(super) completed_units: Option<u64>,
    pub(super) total_units: Option<u64>,
    pub(super) unit: Option<ActivityUnit>,
    pub(super) error: Option<String>,
    /// The classified failure, when the service could classify it.
    ///
    /// `error` stays beside it and is still the only thing that carries the
    /// specifics — the code says 「磁盘空间不足」 and whether 重试 is worth
    /// offering, the message says which volume and how much was needed. A code
    /// without the message would be a row that cannot be acted on; a message
    /// without the code is what this page had before, and it could not be
    /// translated or grouped.
    pub(super) failure: Option<ActivityFailure>,
    pub(super) created_at: DateTime<Utc>,
    pub(super) updated_at: DateTime<Utc>,
    pub(super) available_actions: Vec<ActivityAction>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct ActivityFailure {
    pub(super) code: JobFailureCode,
    /// Whether re-running could succeed without the user changing something
    /// first. `DiskFull` is false — see [`JobFailureCode::retryable`].
    pub(super) retryable: bool,
}

impl ActivityFailure {
    pub(super) fn of(code: Option<JobFailureCode>) -> Option<Self> {
        code.map(|code| Self {
            code,
            retryable: code.retryable(),
        })
    }
}
