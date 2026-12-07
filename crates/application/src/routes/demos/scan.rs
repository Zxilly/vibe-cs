use std::path::{Path, PathBuf};

use axum::{Json, extract::State, http::StatusCode};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;
use vibe_cs_demo::{ParseCancellation, ValidatedDemo, ValidationLimits, validate_demo};
use vibe_cs_domain::{DemoQuery, DemoRecord, DemoStatus, ScanResult};
use vibe_cs_storage::{DemoContentIdentity, DemoContentRecovery};

use crate::{ApiError, ApiJson, ApiResult, AppState};

use super::catalog_path;
use super::import::is_demo_path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ScanBody {
    paths: Vec<String>,
    recursive: bool,
}

pub(super) async fn scan_demos(
    State(state): State<AppState>,
    ApiJson(mut request): ApiJson<ScanBody>,
) -> ApiResult<Json<ScanResult>> {
    if request.paths.is_empty() {
        request.paths = state
            .storage
            .get_config()
            .await?
            .unwrap_or_default()
            .demo_watch_paths;
    }
    if request.paths.is_empty() || request.paths.len() > 64 {
        return Err(ApiError::invalid(
            "demo scan requires between 1 and 64 root paths",
        ));
    }
    if request
        .paths
        .iter()
        .any(|path| !Path::new(path).is_absolute())
    {
        return Err(ApiError::invalid("demo scan roots must be absolute paths"));
    }
    let recursive = request.recursive;
    let roots = request.paths;
    let reconciliation_roots = roots.clone();
    let (candidates, scan_errors) =
        tokio::task::spawn_blocking(move || discover_demos(&roots, recursive))
            .await
            .map_err(|error| {
                tracing::error!(%error, "demo scan worker failed");
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "scan_failed",
                    "Demo scan worker failed",
                )
            })?;
    let discovered = candidates.len() as u64;
    let mut result = import_candidates(&state, candidates, "watch").await?;
    result.discovered = discovered;
    result.errors.splice(0..0, scan_errors);
    result.updated = result
        .updated
        .saturating_add(reconcile_missing_demos(&state, &reconciliation_roots).await?);
    Ok(Json(result))
}

pub(super) async fn import_candidates(
    state: &AppState,
    paths: Vec<String>,
    source: &str,
) -> ApiResult<ScanResult> {
    let mut result = ScanResult {
        discovered: paths.len() as u64,
        imported: 0,
        updated: 0,
        skipped: 0,
        errors: Vec::new(),
    };
    for path in paths {
        match build_demo_record(&path, source).await {
            Ok(mut record) => {
                if let Some(existing) = state.storage.get_demo_by_path(record.path.clone()).await? {
                    let content_changed = existing.file_size != record.file_size
                        || existing
                            .content_sha256
                            .as_ref()
                            .is_some_and(|hash| record.content_sha256.as_ref() != Some(hash));
                    record.id = existing.id;
                    record.created_at = existing.created_at;
                    record.display_name = existing.display_name;
                    record.remark = existing.remark;
                    if content_changed {
                        record.status = DemoStatus::Discovered;
                    } else {
                        record.map_name = existing.map_name;
                        record.match_date = existing.match_date;
                        record.duration_seconds = existing.duration_seconds;
                        record.total_rounds = existing.total_rounds;
                        record.team_a_name = existing.team_a_name;
                        record.team_b_name = existing.team_b_name;
                        record.team_a_score = existing.team_a_score;
                        record.team_b_score = existing.team_b_score;
                        record.player_names = existing.player_names;
                        record.status = if existing.status == DemoStatus::Missing {
                            DemoStatus::Discovered
                        } else {
                            existing.status
                        };
                    }
                    if content_changed {
                        state.storage.replace_demo_content(record.clone()).await?;
                    } else {
                        state.storage.put_demo(record.clone()).await?;
                    }
                    result.updated += 1;
                } else {
                    let outcome = state
                        .storage
                        .put_content_addressed_demo(record.clone())
                        .await?;
                    if outcome.was_inserted() {
                        result.imported += 1;
                    } else if outcome.demo().path == record.path {
                        record = outcome.into_demo();
                        result.updated += 1;
                    } else {
                        let existing = outcome.into_demo();
                        if demo_file_matches_catalog(&existing).await {
                            result.skipped += 1;
                            continue;
                        }
                        record = recover_verified_demo_copy(&state.storage, existing, record)
                            .await?
                            .ok_or_else(|| ApiError::not_found("cataloged Demo"))?;
                        result.updated += 1;
                    }
                }
                state.events.publish("demo", "changed", Some(record.id));
            }
            Err(error) => {
                result.skipped += 1;
                result.errors.push(format!("{path}: {error}"));
            }
        }
    }
    Ok(result)
}

pub(super) async fn demo_file_matches_catalog(demo: &DemoRecord) -> bool {
    if demo.status == DemoStatus::Missing {
        return false;
    }
    let Some(expected_hash) = demo.content_sha256.clone() else {
        return false;
    };
    let expected_size = demo.file_size;
    let path = PathBuf::from(&demo.path);
    tokio::task::spawn_blocking(move || {
        validate_demo(
            &path,
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .is_ok_and(|validated| validated.size == expected_size && validated.sha256 == expected_hash)
    })
    .await
    .unwrap_or(false)
}

pub(super) async fn recover_verified_demo_copy(
    storage: &vibe_cs_storage::Storage,
    existing: DemoRecord,
    incoming: DemoRecord,
) -> Result<Option<DemoRecord>, vibe_cs_storage::StorageError> {
    storage
        .recover_content_addressed_demo(DemoContentRecovery {
            expected: DemoContentIdentity {
                id: existing.id,
                path: existing.path,
                status: existing.status,
                content_sha256: existing.content_sha256.unwrap_or_default(),
                file_size: existing.file_size,
            },
            verified_path: incoming.path,
            verified_file_name: incoming.file_name,
            verified_size: incoming.file_size,
            verified_sha256: incoming.content_sha256.unwrap_or_default(),
        })
        .await
}

pub(super) async fn reconcile_missing_demos(state: &AppState, roots: &[String]) -> ApiResult<u64> {
    let scopes = roots
        .iter()
        .map(PathBuf::from)
        .filter_map(|requested| {
            if requested.is_file() {
                std::fs::canonicalize(requested)
                    .ok()
                    .map(catalog_path)
                    .map(ScanScope::File)
            } else if requested.is_dir() {
                std::fs::canonicalize(requested)
                    .ok()
                    .map(catalog_path)
                    .map(ScanScope::Directory)
            } else if is_demo_path(&requested) {
                Some(ScanScope::File(requested))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if scopes.is_empty() {
        return Ok(0);
    }

    let mut demos = Vec::new();
    let mut page_number = 1;
    loop {
        let page = state
            .storage
            .list_demos(DemoQuery {
                source: Some("watch".to_owned()),
                page: Some(page_number),
                page_size: Some(200),
                ..DemoQuery::default()
            })
            .await?;
        if page.items.is_empty() {
            break;
        }
        demos.extend(page.items);
        if u64::from(page_number) * u64::from(page.page_size) >= page.total {
            break;
        }
        page_number = page_number.saturating_add(1);
    }

    let mut changed = 0_u64;
    for demo in demos {
        if demo.status == DemoStatus::Missing {
            continue;
        }
        let path = catalog_path(&demo.path);
        if scopes.iter().any(|scope| scope.contains(&path)) {
            match tokio::fs::try_exists(&path).await {
                Ok(false) => {
                    state
                        .storage
                        .set_demo_status(demo.id, DemoStatus::Missing)
                        .await?;
                    state.events.publish("demo", "missing", Some(demo.id));
                    changed = changed.saturating_add(1);
                }
                Ok(true) => {}
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "unable to check demo presence");
                }
            }
        }
    }
    Ok(changed)
}

enum ScanScope {
    File(PathBuf),
    Directory(PathBuf),
}

impl ScanScope {
    fn contains(&self, path: &Path) -> bool {
        match self {
            Self::File(file) => path == file,
            Self::Directory(directory) => path.starts_with(directory),
        }
    }
}

pub(super) async fn build_demo_record(path: &str, source: &str) -> Result<DemoRecord, String> {
    let path = catalog_path(
        tokio::fs::canonicalize(path)
            .await
            .map_err(|error| error.to_string())?,
    );
    let validation_path = path.clone();
    let validated = tokio::task::spawn_blocking(move || {
        validate_demo(
            &validation_path,
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
    })
    .await
    .map_err(|error| format!("demo validation task failed: {error}"))?
    .map_err(|error| error.to_string())?;
    record_from_validated(validated, source)
}

pub(super) fn record_from_validated(
    validated: ValidatedDemo,
    source: &str,
) -> Result<DemoRecord, String> {
    let file_name = validated
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "file name is not valid UTF-8".to_owned())?
        .to_owned();
    let display_name = validated
        .path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or(&file_name)
        .to_owned();
    let now = Utc::now();
    Ok(DemoRecord {
        id: Uuid::new_v4(),
        path: validated.path.to_string_lossy().into_owned(),
        file_name,
        display_name,
        source: source.to_owned(),
        status: DemoStatus::Discovered,
        map_name: None,
        match_date: None,
        duration_seconds: None,
        total_rounds: None,
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: Vec::new(),
        remark: String::new(),
        content_sha256: Some(validated.sha256),
        file_size: validated.size,
        created_at: now,
        updated_at: now,
    })
}

fn discover_demos(roots: &[String], recursive: bool) -> (Vec<String>, Vec<String>) {
    const MAXIMUM_DISCOVERED_DEMOS: usize = 10_000;
    let mut paths = Vec::new();
    let mut errors = Vec::new();
    for root in roots {
        if paths.len() >= MAXIMUM_DISCOVERED_DEMOS {
            errors.push(format!(
                "discovery stopped after {MAXIMUM_DISCOVERED_DEMOS} demo files"
            ));
            break;
        }
        match vibe_cs_demo::discover_demos(
            root,
            vibe_cs_demo::DiscoveryOptions {
                recursive,
                maximum_files: MAXIMUM_DISCOVERED_DEMOS - paths.len(),
            },
        ) {
            Ok(report) => {
                paths.extend(
                    report
                        .demos
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned()),
                );
                errors.extend(
                    report
                        .errors
                        .into_iter()
                        .map(|error| format!("{root}: {error}")),
                );
            }
            Err(error) => {
                errors.push(format!("{root}: {error}"));
            }
        }
    }
    paths.sort_unstable();
    paths.dedup();
    (paths, errors)
}
