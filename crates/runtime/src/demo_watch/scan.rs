use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use chrono::Utc;
use tokio::sync::RwLock;
use uuid::Uuid;
use vibe_cs_application::{DemoWatchStatus, EventHub};
use vibe_cs_demo::{DiscoveryOptions, ParseCancellation, ValidatedDemo, ValidationLimits};
use vibe_cs_domain::{DemoQuery, DemoRecord, DemoStatus};
use vibe_cs_storage::{DemoContentIdentity, DemoContentRecovery};

const MAXIMUM_DISCOVERED_DEMOS: usize = 10_000;

#[derive(Debug, Default)]
struct ScanDelta {
    imported: u64,
    updated: u64,
    missing: u64,
    errors: Vec<String>,
}

#[derive(Debug)]
pub(super) enum ScanMode {
    Full,
    Changed(HashSet<PathBuf>),
    Incremental,
}

impl ScanMode {
    fn requires_hash(&self, path: &Path) -> bool {
        match self {
            Self::Full => true,
            Self::Incremental => false,
            Self::Changed(changed) => changed.iter().any(|candidate| {
                candidate == path
                    || (candidate.extension().is_none() && path.starts_with(candidate))
            }),
        }
    }
}

pub(super) async fn scan_and_update(
    storage: &vibe_cs_storage::Storage,
    events: &EventHub,
    roots: &[PathBuf],
    mode: ScanMode,
    status: &RwLock<DemoWatchStatus>,
) {
    let delta = scan_roots(storage, events, roots, mode).await;
    let mut current = status.write().await;
    current.last_scan_at = Some(Utc::now());
    current.imported = delta.imported;
    current.updated = delta.updated;
    current.missing = delta.missing;
    current.last_error = if delta.errors.is_empty() {
        current
            .roots
            .iter()
            .find_map(|root| root.message.clone().filter(|_| root.state == "error"))
    } else {
        Some(delta.errors.join("; "))
    };
    drop(current);
    events.publish(
        "demo_watch",
        if delta.errors.is_empty() {
            "scanned"
        } else {
            "scan_error"
        },
        None,
    );
}

async fn scan_roots(
    storage: &vibe_cs_storage::Storage,
    events: &EventHub,
    roots: &[PathBuf],
    mode: ScanMode,
) -> ScanDelta {
    let mut delta = ScanDelta::default();
    let (roots_for_discovery, unavailable_roots): (Vec<_>, Vec<_>) =
        roots.iter().cloned().partition(|root| {
            std::fs::symlink_metadata(root)
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        });
    let discovery =
        tokio::task::spawn_blocking(move || {
            let mut paths = Vec::new();
            let mut errors = Vec::new();
            for root in roots_for_discovery {
                if paths.len() == MAXIMUM_DISCOVERED_DEMOS {
                    errors.push(format!(
                        "discovery stopped after {MAXIMUM_DISCOVERED_DEMOS} demos"
                    ));
                    break;
                }
                match vibe_cs_demo::discover_demos(
                    &root,
                    DiscoveryOptions {
                        recursive: true,
                        maximum_files: MAXIMUM_DISCOVERED_DEMOS - paths.len(),
                    },
                ) {
                    Ok(report) => {
                        paths.extend(report.demos);
                        errors.extend(report.errors.into_iter().map(|error| {
                            format!("{}: {error}", dunce::simplified(&root).display())
                        }));
                    }
                    Err(error) => {
                        errors.push(format!("{}: {error}", dunce::simplified(&root).display()));
                    }
                }
            }
            paths.sort_unstable();
            paths.dedup();
            (paths, errors)
        })
        .await;
    let (paths, discovery_errors) = match discovery {
        Ok(result) => result,
        Err(error) => {
            delta
                .errors
                .push(format!("discovery worker failed: {error}"));
            return delta;
        }
    };
    delta.errors.extend(discovery_errors);

    let watched = match list_all_watched_demos(storage).await {
        Ok(watched) => watched,
        Err(error) => {
            delta.errors.push(error.to_string());
            return delta;
        }
    };
    let known = watched
        .iter()
        .map(|demo| {
            (
                demo.path.clone(),
                (demo.file_size, demo.content_sha256.is_some()),
            )
        })
        .collect::<HashMap<_, _>>();

    let validation = tokio::task::spawn_blocking(move || {
        let cancellation = ParseCancellation::default();
        paths
            .into_iter()
            .filter(|path| {
                if mode.requires_hash(path) {
                    return true;
                }
                let identity = path.to_string_lossy();
                let Some((known_size, has_hash)) = known.get(identity.as_ref()) else {
                    return true;
                };
                !has_hash
                    || std::fs::metadata(path)
                        .map_or(true, |metadata| metadata.len() != *known_size)
            })
            .map(|path| {
                let result =
                    vibe_cs_demo::validate_demo(&path, ValidationLimits::default(), &cancellation)
                        .map_err(|error| {
                            format!("{}: {error}", dunce::simplified(&path).display())
                        });
                (path, result)
            })
            .collect::<Vec<_>>()
    })
    .await;
    let validations = match validation {
        Ok(validations) => validations,
        Err(error) => {
            delta
                .errors
                .push(format!("validation worker failed: {error}"));
            return delta;
        }
    };
    for (path, validation) in validations {
        let validated = match validation {
            Ok(validated) => validated,
            Err(error) => {
                match storage
                    .get_demo_by_path(path.to_string_lossy().into_owned())
                    .await
                {
                    Ok(Some(existing)) => {
                        let observed_file_size = tokio::fs::metadata(&path)
                            .await
                            .map_or(0, |metadata| metadata.len());
                        match storage
                            .invalidate_demo_content(existing, observed_file_size)
                            .await
                        {
                            Ok(Some(invalidated)) => {
                                events.publish("demo", "invalid", Some(invalidated.id));
                            }
                            Ok(None) => {}
                            Err(storage_error) => delta.errors.push(storage_error.to_string()),
                        }
                    }
                    Ok(None) => {}
                    Err(storage_error) => delta.errors.push(storage_error.to_string()),
                }
                delta.errors.push(error);
                continue;
            }
        };
        match upsert_watched_demo(storage, validated).await {
            Ok(Some((id, changed))) => {
                if changed {
                    delta.updated = delta.updated.saturating_add(1);
                } else {
                    delta.imported = delta.imported.saturating_add(1);
                }
                events.publish("demo", "changed", Some(id));
            }
            Ok(None) => {}
            Err(error) => delta.errors.push(error.to_string()),
        }
    }

    for demo in watched {
        if demo.status != DemoStatus::Missing
            && roots
                .iter()
                .any(|root| Path::new(&demo.path).starts_with(root))
            && (unavailable_roots
                .iter()
                .any(|root| Path::new(&demo.path).starts_with(root))
                || !Path::new(&demo.path).is_file())
        {
            match storage.set_demo_status(demo.id, DemoStatus::Missing).await {
                Ok(_) => {
                    delta.missing = delta.missing.saturating_add(1);
                    events.publish("demo", "missing", Some(demo.id));
                }
                Err(error) => delta.errors.push(error.to_string()),
            }
        }
    }
    delta
}

async fn upsert_watched_demo(
    storage: &vibe_cs_storage::Storage,
    validated: ValidatedDemo,
) -> Result<Option<(Uuid, bool)>, vibe_cs_storage::StorageError> {
    let path = validated.path.to_string_lossy().into_owned();
    if let Some(existing) = storage.get_demo_by_path(path).await? {
        let content_changed = existing.file_size != validated.size
            || existing.content_sha256.as_deref() != Some(validated.sha256.as_str());
        if !content_changed && existing.status != DemoStatus::Missing && existing.source == "watch"
        {
            return Ok(None);
        }
        let mut record = demo_record(validated, "watch");
        record.id = existing.id;
        record.created_at = existing.created_at;
        record.display_name = existing.display_name;
        record.remark = existing.remark;
        if !content_changed {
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
            storage.replace_demo_content(record.clone()).await?;
        } else {
            storage.put_demo(record.clone()).await?;
        }
        return Ok(Some((record.id, true)));
    }
    let record = demo_record(validated, "watch");
    let outcome = storage.put_content_addressed_demo(record.clone()).await?;
    if outcome.was_inserted() {
        Ok(Some((record.id, false)))
    } else if outcome.demo().path == record.path {
        Ok(Some((outcome.demo().id, true)))
    } else {
        let existing = outcome.into_demo();
        if demo_file_matches_catalog(&existing).await {
            return Ok(None);
        }
        let recovered = storage
            .recover_content_addressed_demo(DemoContentRecovery {
                expected: DemoContentIdentity {
                    id: existing.id,
                    path: existing.path,
                    status: existing.status,
                    content_sha256: existing.content_sha256.unwrap_or_default(),
                    file_size: existing.file_size,
                },
                verified_path: record.path,
                verified_file_name: record.file_name,
                verified_size: record.file_size,
                verified_sha256: record.content_sha256.unwrap_or_default(),
            })
            .await?;
        Ok(recovered.map(|demo| (demo.id, true)))
    }
}

async fn demo_file_matches_catalog(demo: &DemoRecord) -> bool {
    if demo.status == DemoStatus::Missing {
        return false;
    }
    let Some(expected_hash) = demo.content_sha256.clone() else {
        return false;
    };
    let expected_size = demo.file_size;
    let path = PathBuf::from(&demo.path);
    tokio::task::spawn_blocking(move || {
        vibe_cs_demo::validate_demo(
            &path,
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .is_ok_and(|validated| validated.size == expected_size && validated.sha256 == expected_hash)
    })
    .await
    .unwrap_or(false)
}

fn demo_record(validated: ValidatedDemo, source: &str) -> DemoRecord {
    let file_name = validated
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("match.dem")
        .to_owned();
    let display_name = validated
        .path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or(&file_name)
        .to_owned();
    let now = Utc::now();
    DemoRecord {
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
    }
}

async fn list_all_watched_demos(
    storage: &vibe_cs_storage::Storage,
) -> Result<Vec<DemoRecord>, vibe_cs_storage::StorageError> {
    let mut demos = Vec::new();
    let mut page_number = 1_u32;
    loop {
        let page = storage
            .list_demos(DemoQuery {
                source: Some("watch".to_owned()),
                page: Some(page_number),
                page_size: Some(200),
                ..DemoQuery::default()
            })
            .await?;
        let empty = page.items.is_empty();
        demos.extend(page.items);
        if empty || u64::from(page_number) * u64::from(page.page_size) >= page.total {
            break;
        }
        page_number = page_number.saturating_add(1);
    }
    Ok(demos)
}
