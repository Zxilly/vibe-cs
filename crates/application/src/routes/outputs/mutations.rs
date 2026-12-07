use std::collections::HashSet;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::{ApiError, ApiJson, ApiQuery, ApiResult, AppState};

use super::{
    MAXIMUM_BATCH_SIZE, conflict, delete_output_record,
    filesystem::{
        ManagedRoots, delete_managed_file_with_rollback, inspect_output_path,
        move_file_without_overwrite, restore_file_after_failed_change, validate_output_file_name,
        validate_preserved_extension,
    },
    load_output, parse_id, persist_output, publish_output_change,
    types::{OutputAvailability, OutputItemDto, OutputKind},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RenameOutputRequest {
    pub(super) file_name: String,
}

pub(super) async fn rename_output(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
    ApiJson(request): ApiJson<RenameOutputRequest>,
) -> ApiResult<Json<OutputItemDto>> {
    let kind = OutputKind::parse(&kind)?;
    let id = parse_id(&id)?;
    let _mutation = state.output_mutations.lock().await;
    let mut output = load_output(&state, kind, id).await?;
    if !output.is_terminal() {
        return Err(conflict("An active export cannot be renamed"));
    }
    validate_output_file_name(&request.file_name)?;
    let roots = ManagedRoots::discover(state.data_dir()).await?;
    let source_state = inspect_output_path(output.path(), &roots).await;
    if !source_state.mutable() {
        return Err(conflict(
            "Only an existing regular file in the managed output directory can be renamed",
        ));
    }
    let source = source_state.canonical_path.ok_or_else(|| {
        conflict("Only an existing regular file in the managed output directory can be renamed")
    })?;
    validate_preserved_extension(&source, &request.file_name)?;
    if source
        .file_name()
        .is_some_and(|name| name == request.file_name.as_str())
    {
        return Ok(Json(output.into_dto(&roots).await));
    }
    let destination = source
        .parent()
        .ok_or_else(|| ApiError::invalid("output file has no parent directory"))?
        .join(&request.file_name);
    move_file_without_overwrite(&source, &destination).await?;
    output.set_path(destination.to_string_lossy().into_owned());
    if let Err(error) = persist_output(&state, output.clone()).await {
        if !restore_file_after_failed_change(&destination, &source).await {
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "output_rollback_failed",
                "The output rename could not be persisted or rolled back",
            ));
        }
        return Err(error);
    }
    publish_output_change(&state, kind, id, "renamed");
    Ok(Json(output.into_dto(&roots).await))
}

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
        publish_output_change(state, kind, id, "deleted");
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
            publish_output_change(state, kind, id, "deleted");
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
            publish_output_change(state, kind, id, "deleted");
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
            publish_output_change(state, kind, id, "deleted");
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BatchDeleteRequest {
    items: Vec<OutputReference>,
    delete_files: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
struct OutputReference {
    kind: OutputKind,
    id: Uuid,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct BatchDeleteItemResult {
    kind: OutputKind,
    id: Uuid,
    result: Option<DeleteOutputResult>,
    error: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct BatchDeleteResponse {
    requested: usize,
    deleted: usize,
    failed: usize,
    items: Vec<BatchDeleteItemResult>,
}

pub(super) async fn batch_delete_outputs(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<BatchDeleteRequest>,
) -> ApiResult<Json<BatchDeleteResponse>> {
    if request.items.is_empty() || request.items.len() > MAXIMUM_BATCH_SIZE {
        return Err(ApiError::invalid(format!(
            "items must contain between 1 and {MAXIMUM_BATCH_SIZE} outputs"
        )));
    }
    let unique = request.items.iter().copied().collect::<HashSet<_>>();
    if unique.len() != request.items.len() {
        return Err(ApiError::invalid("items must not contain duplicates"));
    }

    let requested = request.items.len();
    let mut items = Vec::with_capacity(requested);
    for reference in request.items {
        match delete_stored_output(&state, reference.kind, reference.id, request.delete_files).await
        {
            Ok(result) => items.push(BatchDeleteItemResult {
                kind: reference.kind,
                id: reference.id,
                result: Some(result),
                error: None,
            }),
            Err(error) => items.push(BatchDeleteItemResult {
                kind: reference.kind,
                id: reference.id,
                result: None,
                error: Some(error.to_string()),
            }),
        }
    }
    let deleted = items.iter().filter(|item| item.result.is_some()).count();
    Ok(Json(BatchDeleteResponse {
        requested,
        deleted,
        failed: requested - deleted,
        items,
    }))
}
