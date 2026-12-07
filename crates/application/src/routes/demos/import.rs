use std::path::{Path, PathBuf};

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use uuid::Uuid;
use vibe_cs_demo::{
    ArchiveLimits, ParseCancellation, ValidatedDemo, ValidationLimits, extract_demo_zip_atomic,
    validate_demo,
};
use vibe_cs_domain::ScanResult;

use crate::{ApiError, ApiJson, ApiResult, AppState};

use super::catalog_path;
use super::scan::{
    demo_file_matches_catalog, import_candidates, record_from_validated, recover_verified_demo_copy,
};

pub(super) const MAXIMUM_ARCHIVE_IMPORT_FILES: usize = 32;
const MAXIMUM_EXPANDED_IMPORT_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAXIMUM_EXPANDED_IMPORT_DEMOS: usize = 256;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImportRequest {
    pub(super) paths: Vec<String>,
    pub(super) source: String,
}

pub(super) async fn import_paths(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<ImportRequest>,
) -> ApiResult<Json<ScanResult>> {
    if request.paths.is_empty() || request.paths.len() > 256 {
        return Err(ApiError::invalid(
            "demo import requires between 1 and 256 paths",
        ));
    }
    if !matches!(request.source.as_str(), "local" | "watch" | "download") {
        return Err(ApiError::invalid("unsupported demo import source"));
    }
    if request.source == "local"
        && request
            .paths
            .iter()
            .any(|path| is_zip_path(Path::new(path)))
    {
        return Ok(Json(import_local_bundle(&state, request.paths).await?));
    }
    let result = import_candidates(&state, request.paths, &request.source).await?;
    Ok(Json(result))
}

async fn import_local_bundle(state: &AppState, paths: Vec<String>) -> ApiResult<ScanResult> {
    if paths.len() > MAXIMUM_ARCHIVE_IMPORT_FILES {
        return Err(ApiError::invalid(format!(
            "a local archive batch may contain at most {MAXIMUM_ARCHIVE_IMPORT_FILES} files"
        )));
    }
    let mut inputs = Vec::with_capacity(paths.len());
    for raw in paths {
        let path = PathBuf::from(raw);
        if !path.is_absolute() || !is_import_path(&path) {
            return Err(ApiError::invalid(
                "local archive imports require absolute .dem or .zip paths",
            ));
        }
        let metadata = tokio::fs::symlink_metadata(&path).await.map_err(|error| {
            ApiError::invalid(format!("unable to inspect {}: {error}", path.display()))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ApiError::invalid(format!(
                "local import is not a regular file: {}",
                path.display()
            )));
        }
        inputs.push(path);
    }

    let upload_dir = state.data_dir().join("uploads").join("demos");
    tokio::fs::create_dir_all(&upload_dir).await?;
    let batch_id = Uuid::new_v4();
    let staging_dir = upload_dir.join(format!(".batch-{batch_id}.staging"));
    let final_dir = upload_dir.join(format!("batch-{batch_id}"));
    let prepared = tokio::task::spawn_blocking({
        let staging_dir = staging_dir.clone();
        move || prepare_import_batch(&inputs, &staging_dir)
    })
    .await;
    let prepared = match prepared {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => {
            remove_directory(&staging_dir).await;
            state.events.publish("demo_import", "failed", None);
            return Err(ApiError::invalid(error));
        }
        Err(error) => {
            remove_directory(&staging_dir).await;
            state.events.publish("demo_import", "failed", None);
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "upload_worker_failed",
                format!("Local archive worker failed: {error}"),
            ));
        }
    };
    let Json(result) = publish_prepared_batch(state, prepared, &staging_dir, &final_dir).await?;
    Ok(result)
}

pub(super) async fn publish_prepared_batch(
    state: &AppState,
    prepared: PreparedImportBatch,
    staging_dir: &Path,
    final_dir: &Path,
) -> ApiResult<Json<ScanResult>> {
    if let Err(error) = tokio::fs::rename(staging_dir, final_dir).await {
        remove_directory(staging_dir).await;
        state.events.publish("demo_import", "failed", None);
        return Err(error.into());
    }
    let records = match prepared
        .demos
        .iter()
        .map(|demo| {
            let final_path = final_dir.join(&demo.relative_path);
            record_from_validated(
                ValidatedDemo {
                    path: catalog_path(
                        std::fs::canonicalize(&final_path)
                            .map_err(|error| format!("{}: {error}", final_path.display()))?,
                    ),
                    size: demo.size,
                    sha256: demo.sha256.clone(),
                },
                "local",
            )
        })
        .collect::<Result<Vec<_>, String>>()
    {
        Ok(records) => records,
        Err(error) => {
            remove_directory(final_dir).await;
            state.events.publish("demo_import", "failed", None);
            return Err(ApiError::invalid(error));
        }
    };
    let (inserted, duplicates) = match state.storage.put_unique_demos(records).await {
        Ok(result) => result,
        Err(error) => {
            remove_directory(final_dir).await;
            state.events.publish("demo_import", "failed", None);
            return Err(error.into());
        }
    };
    let mut recovered = Vec::new();
    let mut skipped_duplicates = 0_u64;
    for duplicate in duplicates {
        let Some(hash) = duplicate.content_sha256.clone() else {
            return Err(ApiError::invalid(
                "validated upload lost its content fingerprint",
            ));
        };
        let owner = state
            .storage
            .get_demo_by_hash(hash)
            .await?
            .ok_or_else(|| ApiError::not_found("cataloged Demo"))?;
        if demo_file_matches_catalog(&owner).await {
            remove_uploaded_paths(std::slice::from_ref(&duplicate.path)).await;
            skipped_duplicates = skipped_duplicates.saturating_add(1);
        } else {
            let demo = recover_verified_demo_copy(&state.storage, owner, duplicate)
                .await?
                .ok_or_else(|| ApiError::not_found("cataloged Demo"))?;
            recovered.push(demo);
        }
    }
    if inserted.is_empty() && recovered.is_empty() {
        remove_directory(final_dir).await;
    }
    for demo in inserted.iter().chain(&recovered) {
        state.events.publish("demo", "changed", Some(demo.id));
    }
    state.events.publish("demo_import", "completed", None);
    Ok(Json(ScanResult {
        discovered: prepared.discovered,
        imported: inserted.len() as u64,
        updated: recovered.len() as u64,
        skipped: prepared.skipped.saturating_add(skipped_duplicates),
        errors: Vec::new(),
    }))
}

#[derive(Debug)]
pub(super) struct PreparedImportDemo {
    pub(super) relative_path: PathBuf,
    pub(super) size: u64,
    pub(super) sha256: String,
}

#[derive(Debug)]
pub(super) struct PreparedImportBatch {
    pub(super) demos: Vec<PreparedImportDemo>,
    pub(super) discovered: u64,
    pub(super) skipped: u64,
}

fn prepare_import_batch(
    inputs: &[PathBuf],
    staging_dir: &Path,
) -> Result<PreparedImportBatch, String> {
    std::fs::create_dir(staging_dir).map_err(|error| error.to_string())?;
    let cancellation = ParseCancellation::default();
    let demo_limits = ValidationLimits::default();
    let mut expanded_bytes = 0_u64;
    let mut validated = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let remaining_bytes = MAXIMUM_EXPANDED_IMPORT_BYTES.saturating_sub(expanded_bytes);
        let remaining_demos = MAXIMUM_EXPANDED_IMPORT_DEMOS.saturating_sub(validated.len());
        if remaining_bytes == 0 || remaining_demos == 0 {
            return Err("expanded upload exhausted its batch limits".to_owned());
        }
        if is_zip_path(input) {
            let destination = staging_dir.join(format!("archive-{index}"));
            let report = extract_demo_zip_atomic(
                input,
                &destination,
                ArchiveLimits {
                    maximum_demo_files: remaining_demos,
                    maximum_expanded_bytes: remaining_bytes,
                    ..ArchiveLimits::default()
                },
                demo_limits,
                &cancellation,
            )
            .map_err(|error| format!("{}: {error}", input.display()))?;
            expanded_bytes = expanded_bytes
                .checked_add(report.expanded_bytes)
                .ok_or_else(|| "expanded upload size overflowed".to_owned())?;
            validated.extend(report.demos);
        } else {
            let file_name = input
                .file_name()
                .ok_or_else(|| format!("{} has no file name", input.display()))?;
            let destination_dir = staging_dir.join(format!("file-{index}"));
            std::fs::create_dir(&destination_dir).map_err(|error| error.to_string())?;
            let destination = destination_dir.join(file_name);
            let input_size = std::fs::metadata(input)
                .map_err(|error| error.to_string())?
                .len();
            if input_size > remaining_bytes {
                return Err(format!(
                    "expanded upload exceeds the {MAXIMUM_EXPANDED_IMPORT_BYTES} byte batch limit"
                ));
            }
            std::fs::copy(input, &destination).map_err(|error| error.to_string())?;
            let demo = validate_demo(&destination, demo_limits, &cancellation)
                .map_err(|error| format!("{}: {error}", destination.display()))?;
            expanded_bytes = expanded_bytes
                .checked_add(demo.size)
                .ok_or_else(|| "expanded upload size overflowed".to_owned())?;
            validated.push(demo);
        }
        if expanded_bytes > MAXIMUM_EXPANDED_IMPORT_BYTES {
            return Err(format!(
                "expanded upload exceeds the {MAXIMUM_EXPANDED_IMPORT_BYTES} byte batch limit"
            ));
        }
        if validated.len() > MAXIMUM_EXPANDED_IMPORT_DEMOS {
            return Err(format!(
                "expanded upload contains more than {MAXIMUM_EXPANDED_IMPORT_DEMOS} demos"
            ));
        }
    }

    let discovered = validated.len() as u64;
    let mut seen_hashes = std::collections::HashSet::new();
    let mut demos = Vec::with_capacity(validated.len());
    let mut skipped = 0_u64;
    for demo in validated {
        let relative_path = demo
            .path
            .strip_prefix(staging_dir)
            .map_err(|_| "prepared demo escaped the upload staging directory".to_owned())?
            .to_path_buf();
        if seen_hashes.insert(demo.sha256.clone()) {
            demos.push(PreparedImportDemo {
                relative_path,
                size: demo.size,
                sha256: demo.sha256,
            });
        } else {
            std::fs::remove_file(&demo.path).map_err(|error| error.to_string())?;
            skipped = skipped.saturating_add(1);
        }
    }
    Ok(PreparedImportBatch {
        demos,
        discovered,
        skipped,
    })
}

async fn remove_directory(path: &Path) {
    match tokio::fs::remove_dir_all(path).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(%error, path = %path.display(), "unable to remove upload directory");
        }
        _ => {}
    }
}

async fn remove_uploaded_paths(paths: &[String]) {
    for path in paths {
        match tokio::fs::remove_file(path).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(%error, %path, "unable to remove rolled-back demo upload");
            }
            _ => {}
        }
    }
}

pub(super) fn is_demo_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dem"))
}

fn is_zip_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

fn is_import_path(path: &Path) -> bool {
    is_demo_path(path) || is_zip_path(path)
}
