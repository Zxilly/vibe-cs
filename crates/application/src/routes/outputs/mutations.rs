use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::{ApiError, ApiQuery, ApiResult, AppState};

use super::{
    conflict, delete_output_record,
    filesystem::{ManagedRoots, delete_managed_file_with_rollback, inspect_output_path},
    load_output, parse_id,
    types::{OutputAvailability, OutputKind},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeleteOutputQuery {
    delete_file: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub(super) struct DeleteOutputResult {
    pub(super) id: Uuid,
    pub(super) output_kind: OutputKind,
    pub(super) record_deleted: bool,
    pub(super) file_deleted: bool,
    pub(super) file_action: &'static str,
    pub(super) warning: Option<String>,
}

pub(super) async fn delete_output(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
    ApiQuery(query): ApiQuery<DeleteOutputQuery>,
) -> ApiResult<Json<DeleteOutputResult>> {
    let kind = OutputKind::parse(&kind)?;
    let id = parse_id(&id)?;
    Ok(Json(
        delete_stored_output(&state, kind, id, query.delete_file).await?,
    ))
}

pub(super) async fn delete_stored_output(
    state: &AppState,
    kind: OutputKind,
    id: Uuid,
    delete_file: bool,
) -> ApiResult<DeleteOutputResult> {
    let _mutation = state.output_mutations.lock().await;
    let output = load_output(state, kind, id).await?;
    if !output.is_terminal() {
        return Err(conflict("An active export cannot be deleted"));
    }
    if !delete_file {
        delete_output_record(state, &output).await?;
        return Ok(DeleteOutputResult {
            id,
            output_kind: kind,
            record_deleted: true,
            file_deleted: false,
            file_action: "record_only",
            warning: None,
        });
    }

    let roots = ManagedRoots::discover(state.data_dir()).await?;
    let path_state = inspect_output_path(output.path(), &roots).await;
    match path_state.availability {
        OutputAvailability::Missing => {
            delete_output_record(state, &output).await?;
            Ok(DeleteOutputResult {
                id,
                output_kind: kind,
                record_deleted: true,
                file_deleted: false,
                file_action: "missing_record_removed",
                warning: None,
            })
        }
        OutputAvailability::Present if !path_state.managed => {
            delete_output_record(state, &output).await?;
            Ok(DeleteOutputResult {
                id,
                output_kind: kind,
                record_deleted: true,
                file_deleted: false,
                file_action: "external_file_preserved",
                warning: None,
            })
        }
        OutputAvailability::Present => {
            let source = path_state.canonical_path.ok_or_else(|| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "invalid_output_state",
                    "The managed output path could not be resolved",
                )
            })?;
            let deletion = delete_managed_file_with_rollback(state, &roots, &source, || {
                delete_output_record(state, &output)
            })
            .await?;
            Ok(DeleteOutputResult {
                id,
                output_kind: kind,
                record_deleted: true,
                file_deleted: deletion.file_deleted,
                file_action: deletion.file_action,
                warning: deletion.warning,
            })
        }
        OutputAvailability::Unsafe => Err(conflict(
            "The output path is a symbolic link or non-regular file; delete the record without deleting the file",
        )),
    }
}
