use std::{
    future::Future,
    path::{Component, Path as FilePath, PathBuf},
};

use axum::http::StatusCode;
use tokio::fs;
use uuid::Uuid;

use crate::{ApiError, ApiResult, AppState};

use super::{
    EXPORTS_DIRECTORY, PREVIEWS_DIRECTORY, RECORDINGS_DIRECTORY, TRASH_DIRECTORY, conflict,
    types::OutputAvailability,
};

#[derive(Debug)]
pub(super) struct ManagedRoots {
    data: PathBuf,
    output_directories: Vec<PathBuf>,
}

impl ManagedRoots {
    pub(super) async fn discover(data_dir: &FilePath) -> ApiResult<Self> {
        let data = fs::canonicalize(data_dir)
            .await
            .map(|path| dunce::simplified(&path).to_path_buf())
            .map_err(|error| {
                tracing::error!(%error, path = %data_dir.display(), "unable to resolve data directory");
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "data_directory_unavailable",
                    "The managed data directory is unavailable",
                )
            })?;
        let mut output_directories = Vec::with_capacity(3);
        for name in [RECORDINGS_DIRECTORY, EXPORTS_DIRECTORY, PREVIEWS_DIRECTORY] {
            let directory = data_dir.join(name);
            match fs::canonicalize(&directory)
                .await
                .map(|path| dunce::simplified(&path).to_path_buf())
            {
                Ok(directory) if directory.starts_with(&data) => output_directories.push(directory),
                Ok(directory) => {
                    tracing::warn!(path = %directory.display(), "managed output directory escaped data root");
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::warn!(%error, path = %directory.display(), "unable to inspect managed output directory");
                }
            }
        }
        Ok(Self {
            data,
            output_directories,
        })
    }

    pub(super) fn contains(&self, path: &FilePath) -> bool {
        self.output_directories
            .iter()
            .any(|directory| path.starts_with(directory) && path != directory)
    }
}

#[derive(Debug)]
pub(super) struct OutputPathState {
    pub(super) availability: OutputAvailability,
    pub(super) managed: bool,
    pub(super) canonical_path: Option<PathBuf>,
    pub(super) size_bytes: Option<u64>,
}

impl OutputPathState {
    pub(super) fn mutable(&self) -> bool {
        self.availability == OutputAvailability::Present
            && self.managed
            && self.canonical_path.is_some()
    }
}

pub(super) async fn inspect_output_path(path: &str, roots: &ManagedRoots) -> OutputPathState {
    let requested = PathBuf::from(path);
    if path.trim().is_empty() || !requested.is_absolute() {
        return OutputPathState {
            availability: if path.trim().is_empty() {
                OutputAvailability::Missing
            } else {
                OutputAvailability::Unsafe
            },
            managed: false,
            canonical_path: None,
            size_bytes: None,
        };
    }

    match fs::symlink_metadata(&requested).await {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            OutputPathState {
                availability: OutputAvailability::Unsafe,
                managed: false,
                canonical_path: None,
                size_bytes: None,
            }
        }
        Ok(metadata) => match fs::canonicalize(&requested)
            .await
            .map(|path| dunce::simplified(&path).to_path_buf())
        {
            Ok(canonical_path) => OutputPathState {
                availability: OutputAvailability::Present,
                managed: roots.contains(&canonical_path),
                canonical_path: Some(canonical_path),
                size_bytes: Some(metadata.len()),
            },
            Err(error) => {
                tracing::warn!(%error, path = %requested.display(), "unable to resolve output file");
                OutputPathState {
                    availability: OutputAvailability::Unsafe,
                    managed: false,
                    canonical_path: None,
                    size_bytes: None,
                }
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let managed = requested.parent().is_some_and(|parent| {
                dunce::canonicalize(parent)
                    .is_ok_and(|parent| roots.contains(&parent.join("missing-output-placeholder")))
            });
            OutputPathState {
                availability: OutputAvailability::Missing,
                managed,
                canonical_path: None,
                size_bytes: None,
            }
        }
        Err(error) => {
            tracing::warn!(%error, path = %requested.display(), "unable to inspect output file");
            OutputPathState {
                availability: OutputAvailability::Unsafe,
                managed: false,
                canonical_path: None,
                size_bytes: None,
            }
        }
    }
}

async fn stage_managed_file(
    state: &AppState,
    roots: &ManagedRoots,
    source: &FilePath,
) -> ApiResult<PathBuf> {
    let trash = managed_trash_directory(state, roots, true)
        .await?
        .ok_or_else(|| conflict("The output quarantine directory is unavailable"))?;
    let staged = trash.join(format!("{}.pending-delete", Uuid::new_v4()));
    move_file_without_overwrite(source, &staged).await?;
    Ok(staged)
}

pub(super) async fn managed_trash_directory(
    state: &AppState,
    roots: &ManagedRoots,
    create: bool,
) -> ApiResult<Option<PathBuf>> {
    let requested = state.data_dir().join(TRASH_DIRECTORY);
    if create {
        match fs::create_dir(&requested).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    let metadata = match fs::symlink_metadata(&requested).await {
        Ok(metadata) => metadata,
        Err(error) if !create && error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(conflict("The output quarantine directory is unsafe"));
    }
    let trash = fs::canonicalize(&requested)
        .await
        .map(|path| dunce::simplified(&path).to_path_buf())?;
    if !trash.starts_with(&roots.data) || trash == roots.data {
        return Err(conflict("The output quarantine directory is unsafe"));
    }
    Ok(Some(trash))
}

#[derive(Debug)]
pub(super) struct ManagedFileDeletion {
    pub(super) file_deleted: bool,
    pub(super) file_action: &'static str,
    pub(super) warning: Option<String>,
}

pub(super) async fn delete_managed_file_with_rollback<F, Fut>(
    state: &AppState,
    roots: &ManagedRoots,
    source: &FilePath,
    delete_record: F,
) -> ApiResult<ManagedFileDeletion>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = ApiResult<bool>>,
{
    let staged = stage_managed_file(state, roots, source).await?;
    if let Err(error) = delete_record().await {
        if !restore_file_after_failed_change(&staged, source).await {
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "output_rollback_failed",
                "The output record change failed and the file could not be restored",
            ));
        }
        return Err(error);
    }
    match fs::remove_file(&staged).await {
        Ok(()) => Ok(ManagedFileDeletion {
            file_deleted: true,
            file_action: "managed_file_deleted",
            warning: None,
        }),
        Err(error) => {
            tracing::warn!(%error, path = %staged.display(), "output remains staged for retry cleanup");
            Ok(ManagedFileDeletion {
                file_deleted: false,
                file_action: "managed_file_pending_cleanup",
                warning: Some(
                    "The record was removed, but the staged file is still using disk space; retry staged cleanup"
                        .to_owned(),
                ),
            })
        }
    }
}

pub(super) async fn move_file_without_overwrite(
    source: &FilePath,
    destination: &FilePath,
) -> ApiResult<()> {
    match fs::hard_link(source, destination).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(conflict("A file with that name already exists"));
        }
        Err(error) => return Err(error.into()),
    }
    if let Err(error) = fs::remove_file(source).await {
        if let Err(cleanup_error) = fs::remove_file(destination).await {
            tracing::error!(
                %cleanup_error,
                path = %destination.display(),
                "unable to roll back output link after source removal failed"
            );
        }
        return Err(error.into());
    }
    Ok(())
}

pub(super) async fn restore_file_after_failed_change(
    staged: &FilePath,
    original: &FilePath,
) -> bool {
    if let Err(error) = move_file_without_overwrite(staged, original).await {
        tracing::error!(
            %error,
            staged = %staged.display(),
            original = %original.display(),
            "unable to roll back output filesystem change"
        );
        return false;
    }
    true
}

pub(super) fn validate_output_file_name(file_name: &str) -> ApiResult<()> {
    let file_name = file_name.trim();
    let mut components = FilePath::new(file_name).components();
    if file_name.is_empty()
        || file_name.chars().count() > 180
        || !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
        || file_name.ends_with(['.', ' '])
        || file_name.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
        })
    {
        return Err(ApiError::invalid(
            "file_name must be a safe local file name of at most 180 characters",
        ));
    }
    let stem = file_name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return Err(ApiError::invalid(
            "file_name is reserved by the operating system",
        ));
    }
    Ok(())
}

pub(super) fn validate_preserved_extension(source: &FilePath, file_name: &str) -> ApiResult<()> {
    let source_extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let destination_extension = FilePath::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    if source_extension != destination_extension {
        return Err(ApiError::invalid(
            "file_name must preserve the original file extension",
        ));
    }
    Ok(())
}
