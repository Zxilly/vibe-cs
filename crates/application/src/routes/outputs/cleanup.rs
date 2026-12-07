use std::path::PathBuf;

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use tokio::fs;
use ts_rs::TS;

use crate::{ApiJson, ApiResult, AppState};

use super::{
    MAXIMUM_OUTPUT_SCAN_PER_KIND, MAXIMUM_STAGED_CLEANUP, delete_output_record,
    filesystem::{ManagedRoots, inspect_output_path, managed_trash_directory},
    publish_output_change,
    types::{OutputAvailability, OutputKind, StoredOutput},
};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CleanupMissingRequest {
    kind: Option<OutputKind>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct CleanupMissingResponse {
    pub(super) inspected: usize,
    pub(super) deleted: usize,
    pub(super) scan_limited: bool,
}

/// The records whose file is gone, found the same way whether the caller is
/// about to delete them or only asking how many there are. 恢复中心 prints the
/// count before offering the button, so the scan and the cleanup have to agree
/// on what "missing" means — one function, two callers.
struct MissingOutputs {
    outputs: Vec<StoredOutput>,
    inspected: usize,
    scan_limited: bool,
}

async fn find_missing_outputs(
    state: &AppState,
    roots: &ManagedRoots,
    kind: Option<OutputKind>,
) -> ApiResult<MissingOutputs> {
    let fetch_limit = MAXIMUM_OUTPUT_SCAN_PER_KIND.saturating_add(1);
    let (mut clips, mut exports) = tokio::try_join!(
        state.storage.list_recorded_clips_limited(fetch_limit),
        state.storage.list_export_jobs_limited(None, fetch_limit)
    )?;
    let scan_limited = clips.len() > MAXIMUM_OUTPUT_SCAN_PER_KIND as usize
        || exports.len() > MAXIMUM_OUTPUT_SCAN_PER_KIND as usize;
    clips.truncate(MAXIMUM_OUTPUT_SCAN_PER_KIND as usize);
    exports.truncate(MAXIMUM_OUTPUT_SCAN_PER_KIND as usize);
    let mut candidates = Vec::with_capacity(clips.len() + exports.len());
    if kind.is_none_or(|kind| kind == OutputKind::Recording) {
        candidates.extend(clips.into_iter().map(StoredOutput::Recording));
    }
    if kind.is_none_or(|kind| kind == OutputKind::Export) {
        candidates.extend(
            exports
                .into_iter()
                .filter(|record| record.job.status.is_terminal())
                .map(StoredOutput::Export),
        );
    }
    let inspected = candidates.len();
    let mut outputs = Vec::new();
    for output in candidates {
        if inspect_output_path(output.path(), roots).await.availability
            == OutputAvailability::Missing
        {
            outputs.push(output);
        }
    }
    Ok(MissingOutputs {
        outputs,
        inspected,
        scan_limited,
    })
}

pub(super) async fn cleanup_missing_outputs(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<CleanupMissingRequest>,
) -> ApiResult<Json<CleanupMissingResponse>> {
    let _mutation = state.output_mutations.lock().await;
    let roots = ManagedRoots::discover(state.data_dir()).await?;
    let missing = find_missing_outputs(&state, &roots, request.kind).await?;
    let mut deleted = 0;
    for output in missing.outputs {
        if delete_output_record(&state, &output).await? {
            deleted += 1;
            publish_output_change(&state, output.kind(), output.id(), "deleted");
        }
    }
    Ok(Json(CleanupMissingResponse {
        inspected: missing.inspected,
        deleted,
        scan_limited: missing.scan_limited,
    }))
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct CleanupStagedResponse {
    pub(super) inspected: usize,
    pub(super) deleted: usize,
    pub(super) failed: usize,
    pub(super) scan_limited: bool,
}

/// What the quarantine directory holds: the regular files a cleanup would
/// remove, with their sizes, and the entries it refuses to touch. Symlinks and
/// directories are never removed — a symlink in the trash could point anywhere.
struct StagedFiles {
    files: Vec<(PathBuf, u64)>,
    skipped: usize,
    scan_limited: bool,
}

async fn scan_staged_files(state: &AppState, roots: &ManagedRoots) -> ApiResult<StagedFiles> {
    let mut scan = StagedFiles {
        files: Vec::new(),
        skipped: 0,
        scan_limited: false,
    };
    let Some(trash) = managed_trash_directory(state, roots, false).await? else {
        return Ok(scan);
    };
    let mut directory = fs::read_dir(&trash).await?;
    while let Some(entry) = directory.next_entry().await? {
        if scan.files.len() + scan.skipped == MAXIMUM_STAGED_CLEANUP {
            scan.scan_limited = true;
            break;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).await?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            scan.skipped += 1;
            continue;
        }
        scan.files.push((path, metadata.len()));
    }
    Ok(scan)
}

pub(super) async fn cleanup_staged_outputs(
    State(state): State<AppState>,
) -> ApiResult<Json<CleanupStagedResponse>> {
    let _mutation = state.output_mutations.lock().await;
    let roots = ManagedRoots::discover(state.data_dir()).await?;
    let staged = scan_staged_files(&state, &roots).await?;
    let inspected = staged.files.len() + staged.skipped;
    let mut deleted = 0;
    let mut failed = staged.skipped;
    for (path, _) in staged.files {
        match fs::remove_file(&path).await {
            Ok(()) => deleted += 1,
            Err(error) => {
                failed += 1;
                tracing::warn!(%error, path = %path.display(), "staged output cleanup failed");
            }
        }
    }
    Ok(Json(CleanupStagedResponse {
        inspected,
        deleted,
        failed,
        scan_limited: staged.scan_limited,
    }))
}

/// 恢复中心's read before either cleanup: how many staged files and how many
/// bytes 「清理暂存成片」 would remove, and how many records 「清理失效记录」
/// would drop. Nothing is changed; the same scans feed the two cleanups, so
/// the count the page prints is the count the button acts on.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct RecoveryScanResponse {
    pub(super) staged: StagedOutputScan,
    pub(super) missing: MissingOutputScan,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct StagedOutputScan {
    pub(super) files: usize,
    pub(super) bytes: u64,
    pub(super) scan_limited: bool,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct MissingOutputScan {
    pub(super) records: usize,
    pub(super) scan_limited: bool,
}

pub(super) async fn scan_recovery_outputs(
    State(state): State<AppState>,
) -> ApiResult<Json<RecoveryScanResponse>> {
    let roots = ManagedRoots::discover(state.data_dir()).await?;
    let (staged, missing) = tokio::try_join!(
        scan_staged_files(&state, &roots),
        find_missing_outputs(&state, &roots, None)
    )?;
    Ok(Json(RecoveryScanResponse {
        staged: StagedOutputScan {
            files: staged.files.len(),
            bytes: staged.files.iter().map(|(_, bytes)| bytes).sum(),
            scan_limited: staged.scan_limited,
        },
        missing: MissingOutputScan {
            records: missing.outputs.len(),
            scan_limited: missing.scan_limited,
        },
    }))
}
