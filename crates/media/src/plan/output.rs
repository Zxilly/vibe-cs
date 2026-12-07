use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::{MediaError, MediaResult, io_error};

/// Publishes a non-empty temporary file without replacing an existing output.
///
/// # Errors
///
/// Returns an error if either path is invalid, output already exists, or the
/// same-directory create-new publication fails.
pub fn publish_temporary_output(temporary: &Path, output: &Path) -> MediaResult<()> {
    let metadata = std::fs::metadata(temporary).map_err(|error| io_error(temporary, error))?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(MediaError::EmptyOutput(temporary.to_path_buf()));
    }
    match std::fs::hard_link(temporary, output) {
        Ok(()) => {
            if let Err(error) = std::fs::remove_file(temporary) {
                let _ = std::fs::remove_file(output);
                return Err(io_error(temporary, error));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(MediaError::OutputExists(output.to_path_buf()))
        }
        Err(error) => Err(io_error(output, error)),
    }
}

pub(super) fn temporary_output_path(output: &Path) -> MediaResult<PathBuf> {
    let parent = output
        .parent()
        .ok_or_else(|| MediaError::InvalidInput("output has no parent directory".to_owned()))?;
    if !parent.is_dir() {
        return Err(MediaError::InvalidInput(format!(
            "output directory does not exist: {}",
            parent.display()
        )));
    }
    let stem = output
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| MediaError::InvalidInput("output has no valid file name".to_owned()))?;
    let extension = output
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("mp4");
    Ok(parent.join(format!(".{stem}.partial.{}.{extension}", Uuid::new_v4())))
}
