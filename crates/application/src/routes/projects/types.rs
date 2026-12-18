use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{Project, ProjectChangeGroup, TimelineClipMaterializationState};

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct CreateProjectRequest {
    pub(super) name: String,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: u32,
    pub(super) source_demo_ids: Vec<Uuid>,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct ProjectPatchResult {
    pub(super) project: Project,
    pub(super) change_group: ProjectChangeGroup,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct ProjectDeliveryBlocker {
    pub(super) clip_id: Uuid,
    pub(super) state: TimelineClipMaterializationState,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct ProjectDeliveryGate {
    pub(super) project_id: Uuid,
    pub(super) revision: u64,
    pub(super) ready: bool,
    pub(super) blockers: Vec<ProjectDeliveryBlocker>,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct RevertProjectChangeGroupRequest {
    pub(super) expected_revision: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectRecordingPlanRequest {
    pub(super) expected_revision: u64,
    #[serde(default)]
    pub(super) clip_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::routes) struct ProjectExportRequest {
    pub(in crate::routes) expected_revision: u64,
    pub(in crate::routes) confirm: bool,
    pub(in crate::routes) encoder: String,
    pub(in crate::routes) quality: u8,
    #[serde(default)]
    pub(in crate::routes) range_start_seconds: Option<f64>,
    #[serde(default)]
    pub(in crate::routes) range_end_seconds: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectExportResponse {
    pub(super) job_id: Uuid,
    pub(super) status: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectRenderPreviewRequest {
    pub(super) encoder: String,
    pub(super) quality: u8,
    pub(super) range_start_seconds: f64,
    pub(super) range_end_seconds: f64,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct ProjectRenderPreviewCleanup {
    pub(super) removed: u32,
    pub(super) cancellation_requested: u32,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct CreateNestedSequenceRequest {
    pub(super) base_revision: u64,
    pub(super) name: String,
    pub(super) clip_ids: Vec<Uuid>,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct CreateNestedSequenceResponse {
    pub(super) parent_project: Project,
    pub(super) nested_project: Project,
    pub(super) change_group: ProjectChangeGroup,
    pub(super) preview_job_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct RefreshNestedSequenceRequest {
    pub(super) base_revision: u64,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct RefreshNestedSequenceResponse {
    pub(super) parent_project: Project,
    pub(super) change_group: ProjectChangeGroup,
    pub(super) preview_job_id: Option<Uuid>,
}
