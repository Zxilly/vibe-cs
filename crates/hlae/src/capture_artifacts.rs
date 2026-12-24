//! Validation and decoding boundary for one completed HLAE `afxClassic` take.

mod estimate;
mod exr;
mod snapshot;
#[cfg(test)]
mod tests;
mod tga;

use std::{
    collections::BTreeMap,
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
pub use snapshot::{HlaeTakeSnapshot, snapshot_hlae_take};
pub use tga::decode_hlae_tga_bgra;

use self::{exr::validate_exr_file, snapshot::FrameFormat, tga::validate_tga_file};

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
    /// Every HLAE image stream emitted below the take, keyed by stream name.
    /// The `screen` stream is also exposed through `frames` for the encoder.
    pub passes: BTreeMap<String, HlaePassInventory>,
}

/// One validated HLAE image stream inside a take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlaePassInventory {
    pub directory: PathBuf,
    pub frames: Vec<PathBuf>,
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
/// other than contiguous TGA/EXR streams and optional `audio.wav`, or disagrees
/// with the expected dimensions and audio contract. HLAE writes each named
/// stream below the take directory, so `screen`, `vibeWorld` and `vibeDepth`
/// are inventories rather than unrelated take artifacts.
pub fn inspect_hlae_take(
    managed_output_root: &Path,
    reported_take_directory: &Path,
    expectation: HlaeTakeExpectation,
) -> Result<HlaeTakeInventory, HlaeCaptureArtifactError> {
    let snapshot = snapshot_hlae_take(managed_output_root, reported_take_directory, expectation)?;
    let mut passes = BTreeMap::new();
    for (name, stream) in snapshot.streams {
        if stream.frames.is_empty() {
            return invalid(format!("HLAE {name} stream contains no frames"));
        }
        let mut frames = Vec::with_capacity(stream.frames.len());
        for (expected, frame) in stream.frames.into_iter().enumerate() {
            if frame.index != expected {
                return invalid(format!(
                    "HLAE {name} frame sequence has a gap: expected {expected:05}, found {:05}",
                    frame.index
                ));
            }
            let path = stream.directory.join(frame.file.name);
            match frame.format {
                FrameFormat::Tga => validate_tga_file(&path, expectation.width, expectation.height),
                FrameFormat::Exr => validate_exr_file(&path, expectation.width, expectation.height),
            }?;
            frames.push(path);
        }
        passes.insert(
            name,
            HlaePassInventory {
                directory: stream.directory,
                frames,
                width: expectation.width,
                height: expectation.height,
            },
        );
    }
    let screen = passes.get("screen").ok_or_else(|| {
        HlaeCaptureArtifactError::Invalid("HLAE take contains no screen stream".into())
    })?;
    let audio_wav = snapshot
        .audio
        .map(|file| snapshot.directory.join(file.name));
    if expectation.require_audio && audio_wav.is_none() {
        return invalid("HLAE take is missing required audio.wav");
    }
    if let Some(audio) = &audio_wav {
        validate_wav_marker(audio)?;
    }
    Ok(HlaeTakeInventory {
        directory: snapshot.directory,
        frames: screen.frames.clone(),
        audio_wav,
        width: expectation.width,
        height: expectation.height,
        passes,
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
    if snapshot::is_link(&metadata) || !metadata.is_file() {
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
