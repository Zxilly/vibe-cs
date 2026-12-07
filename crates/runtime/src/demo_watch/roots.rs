use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::RwLock;
use vibe_cs_application::{DemoWatchRootStatus, DemoWatchStatus};

pub(super) async fn configure_roots(
    mut watcher: Option<&mut RecommendedWatcher>,
    previous_roots: &[PathBuf],
    requested_paths: &[String],
    known_roots: &mut HashMap<String, PathBuf>,
    status: &RwLock<DemoWatchStatus>,
) -> Vec<PathBuf> {
    if let Some(watcher) = watcher.as_deref_mut() {
        for root in previous_roots {
            let _ = watcher.unwatch(root);
        }
    }

    let mut roots = Vec::new();
    let mut root_statuses = Vec::with_capacity(requested_paths.len());
    let mut identities = HashSet::new();
    let requested_keys = requested_paths
        .iter()
        .map(|path| watch_path_key(path))
        .collect::<HashSet<_>>();
    known_roots.retain(|key, _| requested_keys.contains(key));
    for requested in requested_paths {
        let path = PathBuf::from(requested);
        let previous_root = known_roots.get(&watch_path_key(requested)).cloned();
        let (state, message, active) = match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => (
                "rejected",
                Some("symbolic-link watch roots are not allowed".to_owned()),
                previous_root,
            ),
            Ok(metadata) if !metadata.is_dir() => (
                "rejected",
                Some("watch root is not a directory".to_owned()),
                previous_root,
            ),
            Ok(_) => match dunce::canonicalize(&path) {
                Ok(canonical) => {
                    let identity = canonical.to_string_lossy().to_lowercase();
                    if !identities.insert(identity) {
                        (
                            "duplicate",
                            Some("watch root duplicates another configured directory".to_owned()),
                            None,
                        )
                    } else if let Some(watcher) = watcher.as_deref_mut() {
                        known_roots.insert(watch_path_key(requested), canonical.clone());
                        match watcher.watch(&canonical, RecursiveMode::Recursive) {
                            Ok(()) => ("watching", None, Some(canonical)),
                            Err(error) => (
                                "error",
                                Some(format!("unable to watch directory: {error}")),
                                None,
                            ),
                        }
                    } else {
                        known_roots.insert(watch_path_key(requested), canonical.clone());
                        (
                            "error",
                            Some("filesystem watcher is unavailable".to_owned()),
                            Some(canonical),
                        )
                    }
                }
                Err(error) => (
                    "error",
                    Some(format!("unable to resolve watch directory: {error}")),
                    None,
                ),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
                "missing",
                Some("watch directory does not exist".to_owned()),
                previous_root,
            ),
            Err(error) => (
                "error",
                Some(format!("unable to inspect watch directory: {error}")),
                None,
            ),
        };
        if let Some(active) = active {
            roots.push(active);
        }
        root_statuses.push(DemoWatchRootStatus {
            path: requested.clone(),
            state: state.to_owned(),
            message,
        });
    }
    let mut current = status.write().await;
    current.running = root_statuses.iter().any(|root| root.state == "watching");
    current.roots = root_statuses;
    current.last_error = current
        .roots
        .iter()
        .find_map(|root| root.message.clone().filter(|_| root.state == "error"));
    roots
}

fn watch_path_key(path: &str) -> String {
    if cfg!(windows) {
        path.strip_prefix(r"\\?\")
            .unwrap_or(path)
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    } else {
        path.trim_end_matches('/').to_owned()
    }
}

pub(super) fn is_relevant_event_path(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
        && (path.extension().is_none()
            || path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dem")))
}
