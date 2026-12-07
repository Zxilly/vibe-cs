//! Validation and decoding boundary for one completed HLAE `afxClassic` take.

mod estimate;
#[cfg(test)]
mod tests;
mod tga;

use std::{
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};

use thiserror::Error;

pub(crate) use estimate::estimate_validated_hlae_capture_resources;
pub use estimate::{
    HlaeCaptureResourceEstimate, HlaeFrameCountBounds, estimate_hlae_capture_resources,
    estimate_hlae_capture_span_resources, hlae_frame_count_bounds,
};
pub use tga::decode_hlae_tga_bgra;

use self::tga::validate_tga_file;

/// Maximum number of frames accepted from one HLAE take.
pub const HLAE_TAKE_MAX_FRAMES: usize = 2_160_000;
/// Hard upper bound for raw image-sequence and PCM staging from one job.
pub const HLAE_TAKE_MAX_ESTIMATED_BYTES: u64 = 512 * 1_024 * 1_024 * 1_024;
const HLAE_TGA_HEADER_BYTES: usize = 18;
const HLAE_TGA_MAX_DECODED_BYTES: usize = 256 * 1_024 * 1_024;
const HLAE_FRAME_COUNT_LOWER_TOLERANCE: usize = 2;
const HLAE_FRAME_COUNT_UPPER_TOLERANCE: usize = 3;

/// Expected shape of one application-managed HLAE take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HlaeTakeExpectation {
    pub width: u32,
    pub height: u32,
    pub require_audio: bool,
    pub maximum_frames: usize,
}

/// A validated, contiguous HLAE screen sequence and its optional game mix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlaeTakeInventory {
    pub directory: PathBuf,
    pub frames: Vec<PathBuf>,
    pub audio_wav: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
}

/// Errors raised while binding or decoding HLAE capture output.
#[derive(Debug, Error)]
pub enum HlaeCaptureArtifactError {
    #[error("invalid HLAE take: {0}")]
    Invalid(String),
    #[error("unable to read HLAE take artifact: {0}")]
    Io(#[from] std::io::Error),
}

/// Binds a reported HLAE take directory to the application's managed root.
///
/// # Errors
///
/// Returns an error when the take escapes the managed root, contains anything
/// other than a contiguous `00000.tga` sequence and optional `audio.wav`, or
/// disagrees with the expected dimensions and audio contract.
pub fn inspect_hlae_take(
    managed_output_root: &Path,
    reported_take_directory: &Path,
    expectation: HlaeTakeExpectation,
) -> Result<HlaeTakeInventory, HlaeCaptureArtifactError> {
    validate_expectation(expectation)?;
    let managed_output_root = dunce::canonicalize(managed_output_root)?;
    let take_directory = dunce::canonicalize(reported_take_directory)?;
    if !managed_output_root.is_dir()
        || !take_directory.is_dir()
        || take_directory == managed_output_root
        || !take_directory.starts_with(&managed_output_root)
    {
        return invalid("take directory must be a strict descendant of the managed root");
    }

    let mut indexed_frames = Vec::new();
    let mut audio_wav = None;
    for entry in fs::read_dir(&take_directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return invalid(format!(
                "unexpected non-file take artifact: {}",
                path.display()
            ));
        }
        let name = entry.file_name().into_string().map_err(|_| {
            HlaeCaptureArtifactError::Invalid("take artifact names must be UTF-8".into())
        })?;
        if name == "audio.wav" {
            if audio_wav.replace(path).is_some() {
                return invalid("duplicate audio.wav artifact");
            }
            continue;
        }
        let Some(stem) = name.strip_suffix(".tga") else {
            return invalid(format!("unexpected take artifact: {name}"));
        };
        if stem.len() < 5 || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
            return invalid(format!("invalid HLAE frame name: {name}"));
        }
        let index = stem.parse::<usize>().map_err(|_| {
            HlaeCaptureArtifactError::Invalid(format!("invalid HLAE frame index: {name}"))
        })?;
        if format!("{index:05}") != stem {
            return invalid(format!("non-canonical HLAE frame name: {name}"));
        }
        if indexed_frames.len() >= expectation.maximum_frames {
            return invalid(format!(
                "HLAE take exceeds the {} frame limit",
                expectation.maximum_frames
            ));
        }
        validate_tga_file(&path, expectation.width, expectation.height)?;
        indexed_frames.push((index, path));
    }
    indexed_frames.sort_by_key(|(index, _)| *index);
    if indexed_frames.is_empty() {
        return invalid("HLAE take contains no screen frames");
    }
    for (expected, (actual, _)) in indexed_frames.iter().enumerate() {
        if expected != *actual {
            return invalid(format!(
                "HLAE frame sequence has a gap: expected {expected:05}, found {actual:05}"
            ));
        }
    }
    if expectation.require_audio && audio_wav.is_none() {
        return invalid("HLAE take is missing required audio.wav");
    }
    if let Some(audio) = &audio_wav {
        validate_wav_marker(audio)?;
    }
    Ok(HlaeTakeInventory {
        directory: take_directory,
        frames: indexed_frames.into_iter().map(|(_, path)| path).collect(),
        audio_wav,
        width: expectation.width,
        height: expectation.height,
    })
}

fn validate_expectation(expectation: HlaeTakeExpectation) -> Result<(), HlaeCaptureArtifactError> {
    if expectation.width == 0
        || expectation.height == 0
        || expectation.width > u32::from(u16::MAX)
        || expectation.height > u32::from(u16::MAX)
        || expectation.maximum_frames == 0
        || expectation.maximum_frames > HLAE_TAKE_MAX_FRAMES
    {
        return invalid("HLAE take expectation is outside bounded limits");
    }
    Ok(())
}

fn validate_wav_marker(path: &Path) -> Result<(), HlaeCaptureArtifactError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return invalid("audio.wav must be a regular non-link file");
    }
    let mut file = fs::File::open(path)?;
    let mut marker = [0_u8; 12];
    file.read_exact(&mut marker)?;
    if &marker[..4] != b"RIFF" || &marker[8..12] != b"WAVE" {
        return invalid("audio.wav is not a RIFF/WAVE artifact");
    }
    Ok(())
}

fn invalid<T>(message: impl Into<String>) -> Result<T, HlaeCaptureArtifactError> {
    Err(HlaeCaptureArtifactError::Invalid(message.into()))
}
