use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct MediaAsset {
    pub id: Uuid,
    pub project_id: Option<Uuid>,
    pub path: String,
    pub name: String,
    pub kind: String,
    pub duration_seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub file_size: u64,
    pub has_audio: bool,
    pub proxy_path: Option<String>,
    pub proxy_status: MediaProxyStatus,
    pub waveform: Option<Vec<f32>>,
    pub metadata_status: MediaMetadataStatus,
    pub markers: Vec<crate::EditorMarker>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
#[ts(export)]
pub enum MediaProxyStatus {
    NotRequested,
    Generating {
        started_at: DateTime<Utc>,
    },
    Ready {
        generated_at: DateTime<Utc>,
    },
    Failed {
        message: String,
        failed_at: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
#[ts(export)]
pub enum MediaMetadataStatus {
    Pending,
    Ready,
    Unavailable { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ExportJob {
    pub id: Uuid,
    pub project_id: Uuid,
    pub project_revision: u64,
    pub range_start_seconds: f64,
    pub range_end_seconds: f64,
    pub status: crate::JobStatus,
    pub progress: f64,
    pub output_path: String,
    pub error: Option<String>,
    pub error_code: Option<crate::JobFailureCode>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
