use std::path::Path as FilePath;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{JobStatus, RecordedClip};
use vibe_cs_storage::ExportJobRecord;

use crate::{ApiError, ApiResult};

use super::filesystem::{ManagedRoots, inspect_output_path};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum OutputKind {
    Recording,
    Export,
}

impl OutputKind {
    pub(super) fn parse(value: &str) -> ApiResult<Self> {
        match value {
            "recording" => Ok(Self::Recording),
            "export" => Ok(Self::Export),
            _ => Err(ApiError::invalid("output kind must be recording or export")),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum OutputAvailability {
    Present,
    Missing,
    Unsafe,
}

/// What the artboard prints under an output's name: 「42 秒 · 60 fps · 186 MB ·
/// H.264 / AAC」 and the 「1920×1080」 plate beside it.
///
/// Every field is optional and for one reason each, not as a blanket hedge: a
/// still image has no duration or frame rate, an audio-only export has no
/// resolution, a file that has gone missing cannot be probed at all, and a
/// container the linked `FFmpeg` cannot open answers nothing rather than
/// guessing from the extension.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub(crate) struct OutputMediaInfo {
    pub(super) width: Option<u32>,
    pub(super) height: Option<u32>,
    pub(super) duration_seconds: Option<f64>,
    /// Exact, as a reduced rational string — `"60"`, `"30000/1001"`. A 29.97
    /// printed as a float stops being distinguishable from 30.
    pub(super) frame_rate: Option<String>,
    pub(super) video_codec: Option<String>,
    pub(super) audio_codec: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub(super) struct OutputItemDto {
    pub(super) id: Uuid,
    pub(super) output_kind: OutputKind,
    pub(super) media_kind: String,
    pub(super) title: String,
    pub(super) status: JobStatus,
    pub(super) progress: f64,
    pub(super) path: String,
    pub(super) file_name: String,
    pub(super) availability: OutputAvailability,
    pub(super) managed: bool,
    pub(super) mutable: bool,
    pub(super) size_bytes: Option<u64>,
    /// Probed from the file, and `None` whenever it could not be — see
    /// [`OutputMediaInfo`]. Filled for the current page only: probing every
    /// output in the library to render twenty rows would open several hundred
    /// containers per keystroke in the search box.
    pub(super) media: Option<OutputMediaInfo>,
    pub(super) project_id: Option<Uuid>,
    pub(super) project_revision: Option<u64>,
    pub(super) demo_id: Option<Uuid>,
    pub(super) error: Option<String>,
    pub(super) created_at: DateTime<Utc>,
    pub(super) updated_at: DateTime<Utc>,
}

#[derive(Debug, Default, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct OutputListQuery {
    #[ts(optional)]
    pub(super) project_id: Option<Uuid>,
    #[ts(optional)]
    pub(super) page: Option<u32>,
    #[ts(optional)]
    pub(super) page_size: Option<u32>,
    #[ts(optional)]
    pub(super) kind: Option<OutputKind>,
    #[ts(optional)]
    pub(super) status: Option<JobStatus>,
    #[ts(optional)]
    pub(super) availability: Option<OutputAvailability>,
    #[ts(optional)]
    pub(super) search: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct OutputPageDto {
    pub(super) items: Vec<OutputItemDto>,
    pub(super) total: u64,
    pub(super) page: u32,
    pub(super) page_size: u32,
    pub(super) scan_limited: bool,
}

#[derive(Debug, Clone)]
pub(super) enum StoredOutput {
    Recording(RecordedClip),
    Export(ExportJobRecord),
}

impl StoredOutput {
    pub(super) fn id(&self) -> Uuid {
        match self {
            Self::Recording(clip) => clip.id,
            Self::Export(record) => record.job.id,
        }
    }

    pub(super) fn kind(&self) -> OutputKind {
        match self {
            Self::Recording(_) => OutputKind::Recording,
            Self::Export(_) => OutputKind::Export,
        }
    }

    pub(super) fn path(&self) -> &str {
        match self {
            Self::Recording(clip) => &clip.path,
            Self::Export(record) => &record.job.output_path,
        }
    }

    pub(super) fn status(&self) -> JobStatus {
        match self {
            Self::Recording(_) => JobStatus::Completed,
            Self::Export(record) => record.job.status,
        }
    }

    pub(super) fn is_terminal(&self) -> bool {
        matches!(self, Self::Recording(_)) || self.status().is_terminal()
    }

    pub(super) fn set_path(&mut self, path: String) {
        match self {
            Self::Recording(clip) => clip.path = path,
            Self::Export(record) => {
                record.job.output_path = path;
                record.job.updated_at = Utc::now();
            }
        }
    }

    pub(super) async fn into_dto(self, roots: &ManagedRoots) -> OutputItemDto {
        let path_state = inspect_output_path(self.path(), roots).await;
        let path = crate::sanitize_verbatim_paths(self.path());
        let file_name = FilePath::new(&path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        match self {
            Self::Recording(clip) => OutputItemDto {
                id: clip.id,
                output_kind: OutputKind::Recording,
                media_kind: clip.category,
                title: clip.title,
                status: JobStatus::Completed,
                progress: 1.0,
                path,
                file_name,
                availability: path_state.availability,
                managed: path_state.managed,
                mutable: path_state.mutable(),
                size_bytes: path_state.size_bytes,
                media: None,
                project_id: None,
                project_revision: None,
                demo_id: clip.demo_id,
                error: None,
                created_at: clip.created_at,
                updated_at: clip.created_at,
            },
            Self::Export(record) => {
                let mutable = record.job.status.is_terminal() && path_state.mutable();
                let title = if file_name.is_empty() {
                    format!("{} export", record.kind)
                } else {
                    file_name.clone()
                };
                OutputItemDto {
                    id: record.job.id,
                    output_kind: OutputKind::Export,
                    media_kind: record.kind,
                    title,
                    status: record.job.status,
                    progress: record.job.progress,
                    path,
                    file_name,
                    availability: path_state.availability,
                    managed: path_state.managed,
                    mutable,
                    size_bytes: path_state.size_bytes,
                    media: None,
                    project_id: Some(record.job.project_id),
                    project_revision: Some(record.job.project_revision),
                    demo_id: None,
                    error: record
                        .job
                        .error
                        .as_deref()
                        .map(crate::sanitize_verbatim_paths),
                    created_at: record.job.created_at,
                    updated_at: record.job.updated_at,
                }
            }
        }
    }
}
