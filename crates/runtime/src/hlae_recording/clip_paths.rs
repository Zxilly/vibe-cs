use std::{fs, path::Path};

use vibe_cs_domain::{DomainError, RecordedClip};

use super::MANAGED_CAPTURE_BACKEND;
use super::roots::{
    canonical_plain_directory, managed_path_error, metadata_is_reparse_point, validated_mp4_name,
};

pub(super) fn managed_hlae_clip_paths(
    clip: &RecordedClip,
) -> Result<Option<(&Path, &Path)>, DomainError> {
    if clip
        .metadata
        .get("capture_backend")
        .and_then(serde_json::Value::as_str)
        != Some(MANAGED_CAPTURE_BACKEND)
    {
        return Ok(None);
    }
    let root = clip
        .metadata
        .get("managed_recordings_root")
        .and_then(serde_json::Value::as_str)
        .map(Path::new)
        .ok_or_else(|| managed_path_error("managed recording root evidence is missing"))?;
    let expected = clip
        .metadata
        .get("managed_output_identity")
        .and_then(serde_json::Value::as_str)
        .map(Path::new)
        .ok_or_else(|| managed_path_error("managed recording output evidence is missing"))?;
    let clip_path = Path::new(&clip.path);
    if !root.is_absolute()
        || !expected.is_absolute()
        || !clip_path.is_absolute()
        || clip_path != expected
        || expected.parent() != Some(root)
        || !expected.starts_with(root)
        || expected
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| validated_mp4_name(name).ok())
            .is_none()
    {
        return Err(managed_path_error(
            "recorded clip identity is outside its managed recordings root",
        ));
    }
    Ok(Some((root, expected)))
}

pub(crate) fn validate_managed_hlae_clip_path(clip: &RecordedClip) -> Result<(), DomainError> {
    let Some((root, expected)) = managed_hlae_clip_paths(clip)? else {
        return Ok(());
    };
    let canonical_root = canonical_plain_directory(root, "managed recordings root")?;
    if canonical_root != root {
        return Err(managed_path_error(
            "managed recordings root identity changed before publication",
        ));
    }
    let metadata = fs::symlink_metadata(expected).map_err(|error| {
        managed_path_error(format!(
            "unable to inspect managed recorded clip {}: {error}",
            expected.display()
        ))
    })?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
    {
        return Err(managed_path_error(
            "managed recorded clip must be a regular non-link file",
        ));
    }
    let canonical_output = dunce::canonicalize(expected).map_err(|error| {
        managed_path_error(format!(
            "unable to resolve managed recorded clip {}: {error}",
            expected.display()
        ))
    })?;
    if canonical_output != expected
        || canonical_output.parent() != Some(canonical_root.as_path())
        || !canonical_output.starts_with(&canonical_root)
    {
        return Err(managed_path_error(
            "managed recorded clip identity changed before publication",
        ));
    }
    Ok(())
}

pub(crate) async fn remove_managed_hlae_unpublished_clip(
    clip: &RecordedClip,
) -> Option<Result<(), DomainError>> {
    let paths = match managed_hlae_clip_paths(clip) {
        Ok(Some(paths)) => paths,
        Ok(None) => return None,
        Err(error) => return Some(Err(error)),
    };
    let (root, expected) = paths;
    let canonical_root = match canonical_plain_directory(root, "managed recordings root") {
        Ok(canonical) if canonical == root => canonical,
        Ok(_) => {
            return Some(Err(managed_path_error(
                "managed recordings root identity changed before cleanup",
            )));
        }
        Err(error) => return Some(Err(error)),
    };
    let metadata = match fs::symlink_metadata(expected) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Ok(())),
        Err(error) => {
            return Some(Err(managed_path_error(format!(
                "unable to inspect unpublished managed clip {}: {error}",
                expected.display()
            ))));
        }
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
    {
        return Some(Err(managed_path_error(
            "refusing to remove an unpublished managed clip that is not a regular non-link file",
        )));
    }
    let canonical_output = match dunce::canonicalize(expected) {
        Ok(path) => path,
        Err(error) => {
            return Some(Err(managed_path_error(format!(
                "unable to resolve unpublished managed clip {}: {error}",
                expected.display()
            ))));
        }
    };
    if canonical_output != expected
        || canonical_output.parent() != Some(canonical_root.as_path())
        || !canonical_output.starts_with(&canonical_root)
    {
        return Some(Err(managed_path_error(
            "refusing to remove an unpublished clip whose managed identity changed",
        )));
    }
    Some(
        tokio::fs::remove_file(expected)
            .await
            .or_else(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .map_err(|error| {
                managed_path_error(format!(
                    "unable to remove unpublished managed clip {}: {error}",
                    expected.display()
                ))
            }),
    )
}
