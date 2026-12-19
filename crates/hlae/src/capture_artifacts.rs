//! Validation and decoding boundary for one completed HLAE `afxClassic` take.

mod estimate;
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
pub use tga::decode_hlae_tga_bgra;

use self::tga::validate_tga_file;

/// Maximum number of frames accepted from one HLAE take.
pub const HLAE_TAKE_MAX_FRAMES: usize = 2_160_000;
/// Hard upper bound for raw image-sequence and PCM staging from one job.
pub const HLAE_TAKE_MAX_ESTIMATED_BYTES: u64 = 512 * 1_024 * 1_024 * 1_024;
const HLAE_TGA_HEADER_BYTES: usize = 18;
const HLAE_TGA_MAX_DECODED_BYTES: usize = 256 * 1_024 * 1_024;
const HLAE_EXR_MAGIC: [u8; 4] = [0x76, 0x2f, 0x31, 0x01];
const HLAE_EXR_MAGIC_BYTES: u64 = 4;
const HLAE_EXR_MAX_BYTES: u64 = 512 * 1_024 * 1_024;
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

    let mut root_frames = Vec::new();
    let mut passes = BTreeMap::new();
    let mut audio_wav = None;
    for entry in fs::read_dir(&take_directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return invalid(format!(
                "unexpected symlink take artifact: {}",
                path.display()
            ));
        }
        if metadata.is_dir() {
            let name = entry.file_name().into_string().map_err(|_| {
                HlaeCaptureArtifactError::Invalid("HLAE stream names must be UTF-8".into())
            })?;
            let pass = inspect_hlae_stream(&path, &name, expectation)?;
            if passes.insert(name.clone(), pass).is_some() {
                return invalid(format!("duplicate HLAE stream: {name}"));
            }
            continue;
        }
        if !metadata.is_file() {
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
        if root_frames.len() >= expectation.maximum_frames {
            return invalid(format!(
                "HLAE take exceeds the {} frame limit",
                expectation.maximum_frames
            ));
        }
        validate_tga_file(&path, expectation.width, expectation.height)?;
        root_frames.push((index, path));
    }
    let root_frames = validate_frame_sequence(root_frames, "take root")?;
    if !root_frames.is_empty()
        && passes
            .insert(
                "screen".to_owned(),
                HlaePassInventory {
                    directory: take_directory.clone(),
                    frames: root_frames.clone(),
                    width: expectation.width,
                    height: expectation.height,
                },
            )
            .is_some()
    {
        return invalid("duplicate screen stream");
    }
    let screen = passes.get("screen").ok_or_else(|| {
        HlaeCaptureArtifactError::Invalid("HLAE take contains no screen stream".into())
    })?;
    if expectation.require_audio && audio_wav.is_none() {
        return invalid("HLAE take is missing required audio.wav");
    }
    if let Some(audio) = &audio_wav {
        validate_wav_marker(audio)?;
    }
    Ok(HlaeTakeInventory {
        directory: take_directory,
        frames: screen.frames.clone(),
        audio_wav,
        width: expectation.width,
        height: expectation.height,
        passes,
    })
}

fn inspect_hlae_stream(
    directory: &Path,
    name: &str,
    expectation: HlaeTakeExpectation,
) -> Result<HlaePassInventory, HlaeCaptureArtifactError> {
    if name.is_empty() || name == "." || name == ".." || name.len() > 64 {
        return invalid(format!("invalid HLAE stream name: {name:?}"));
    }
    let mut indexed_frames = Vec::new();
    let mut extension = None;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return invalid(format!(
                "unexpected {name} stream artifact: {}",
                path.display()
            ));
        }
        let file_name = entry.file_name().into_string().map_err(|_| {
            HlaeCaptureArtifactError::Invalid(format!("{name} stream artifact names must be UTF-8"))
        })?;
        let (stem, current_extension) = if let Some(stem) = file_name.strip_suffix(".tga") {
            (stem, "tga")
        } else if name == "vibeDepth" {
            let Some(stem) = file_name.strip_suffix(".exr") else {
                return invalid(format!("unexpected {name} stream artifact: {file_name}"));
            };
            (stem, "exr")
        } else {
            return invalid(format!("unexpected {name} stream artifact: {file_name}"));
        };
        if extension
            .replace(current_extension)
            .is_some_and(|previous| previous != current_extension)
        {
            return invalid(format!("mixed image formats in HLAE {name} stream"));
        }
        let index = parse_frame_index(stem, &file_name)?;
        if indexed_frames.len() >= expectation.maximum_frames {
            return invalid(format!(
                "HLAE {name} stream exceeds the {} frame limit",
                expectation.maximum_frames
            ));
        }
        if current_extension == "tga" {
            validate_tga_file(&path, expectation.width, expectation.height)?;
        } else {
            validate_exr_file(&path, expectation.width, expectation.height)?;
        }
        indexed_frames.push((index, path));
    }
    let frames = validate_frame_sequence(indexed_frames, name)?;
    if frames.is_empty() {
        return invalid(format!("HLAE {name} stream contains no frames"));
    }
    Ok(HlaePassInventory {
        directory: directory.to_path_buf(),
        frames,
        width: expectation.width,
        height: expectation.height,
    })
}

fn validate_exr_file(
    path: &Path,
    expected_width: u32,
    expected_height: u32,
) -> Result<(), HlaeCaptureArtifactError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return invalid("HLAE EXR frame must be a regular non-link file");
    }
    if metadata.len() < HLAE_EXR_MAGIC_BYTES || metadata.len() > HLAE_EXR_MAX_BYTES {
        return invalid(format!(
            "HLAE EXR frame has an invalid size: {}",
            path.display()
        ));
    }
    let file = fs::File::open(path)?;
    let mut header = Vec::with_capacity(64 * 1024);
    file.take(64 * 1024 + 1).read_to_end(&mut header)?;
    if header.len() > 64 * 1024 || header.len() < 8 || header[..4] != HLAE_EXR_MAGIC {
        return invalid(format!(
            "HLAE EXR frame has an invalid magic: {}",
            path.display()
        ));
    }
    let mut offset = 8;
    let mut data_window = None;
    loop {
        let name = read_exr_cstring(&header, &mut offset).ok_or_else(|| {
            HlaeCaptureArtifactError::Invalid("HLAE EXR header is truncated".into())
        })?;
        if name.is_empty() {
            break;
        }
        let kind = read_exr_cstring(&header, &mut offset).ok_or_else(|| {
            HlaeCaptureArtifactError::Invalid("HLAE EXR header is truncated".into())
        })?;
        let size = read_exr_u32(&header, &mut offset).ok_or_else(|| {
            HlaeCaptureArtifactError::Invalid("HLAE EXR header is truncated".into())
        })? as usize;
        let end = offset.checked_add(size).ok_or_else(|| {
            HlaeCaptureArtifactError::Invalid("HLAE EXR attribute size overflow".into())
        })?;
        if end > header.len() {
            return invalid("HLAE EXR attribute extends beyond the bounded header");
        }
        if name == "dataWindow" && kind == "box2i" && size == 16 {
            let min_x = i32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
            let min_y = i32::from_le_bytes(header[offset + 4..offset + 8].try_into().unwrap());
            let max_x = i32::from_le_bytes(header[offset + 8..offset + 12].try_into().unwrap());
            let max_y = i32::from_le_bytes(header[offset + 12..offset + 16].try_into().unwrap());
            if max_x < min_x || max_y < min_y {
                return invalid("HLAE EXR dataWindow is inverted");
            }
            data_window = Some((
                u32::try_from(i64::from(max_x) - i64::from(min_x) + 1).map_err(|_| {
                    HlaeCaptureArtifactError::Invalid("HLAE EXR dataWindow width is invalid".into())
                })?,
                u32::try_from(i64::from(max_y) - i64::from(min_y) + 1).map_err(|_| {
                    HlaeCaptureArtifactError::Invalid(
                        "HLAE EXR dataWindow height is invalid".into(),
                    )
                })?,
            ));
        }
        offset = end;
    }
    if data_window != Some((expected_width, expected_height)) {
        return invalid("HLAE EXR dataWindow disagrees with the capture dimensions");
    }
    Ok(())
}

fn read_exr_cstring<'a>(bytes: &'a [u8], offset: &mut usize) -> Option<&'a str> {
    if *offset >= bytes.len() {
        return None;
    }
    let start = *offset;
    let end = bytes[start..].iter().position(|byte| *byte == 0)? + start;
    *offset = end + 1;
    std::str::from_utf8(&bytes[start..end]).ok()
}

fn read_exr_u32(bytes: &[u8], offset: &mut usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let value = u32::from_le_bytes(bytes.get(*offset..end)?.try_into().ok()?);
    *offset = end;
    Some(value)
}

fn parse_frame_index(stem: &str, name: &str) -> Result<usize, HlaeCaptureArtifactError> {
    if stem.len() < 5 || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
        return invalid(format!("invalid HLAE frame name: {name}"));
    }
    let index = stem.parse::<usize>().map_err(|_| {
        HlaeCaptureArtifactError::Invalid(format!("invalid HLAE frame index: {name}"))
    })?;
    if format!("{index:05}") != stem {
        return invalid(format!("non-canonical HLAE frame name: {name}"));
    }
    Ok(index)
}

fn validate_frame_sequence(
    mut indexed_frames: Vec<(usize, PathBuf)>,
    stream_name: &str,
) -> Result<Vec<PathBuf>, HlaeCaptureArtifactError> {
    indexed_frames.sort_by_key(|(index, _)| *index);
    for (expected, (actual, _)) in indexed_frames.iter().enumerate() {
        if expected != *actual {
            return invalid(format!(
                "HLAE {stream_name} frame sequence has a gap: expected {expected:05}, found {actual:05}"
            ));
        }
    }
    Ok(indexed_frames.into_iter().map(|(_, path)| path).collect())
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
