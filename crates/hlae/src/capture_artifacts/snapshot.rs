//! File names and metadata shared by polling and final inspection.
//! Frames can still be growing or missing while polling.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{HlaeCaptureArtifactError, HlaeTakeExpectation, invalid, validate_expectation};

const MAX_NAMED_STREAMS: usize = 16;

/// A metadata-only observation of a take, comparable across flush polls.
#[derive(Debug, PartialEq, Eq)]
pub struct HlaeTakeSnapshot {
    pub(super) directory: PathBuf,
    pub(super) streams: BTreeMap<String, StreamSnapshot>,
    pub(super) audio: Option<FileSnapshot>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct StreamSnapshot {
    pub(super) directory: PathBuf,
    pub(super) frames: Vec<FrameSnapshot>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FrameSnapshot {
    pub(super) index: usize,
    pub(super) format: FrameFormat,
    pub(super) file: FileSnapshot,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum FrameFormat {
    Tga,
    Exr,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FileSnapshot {
    pub(super) name: String,
    byte_length: u64,
    modified_at: SystemTime,
}

impl FileSnapshot {
    fn read(name: String, metadata: &fs::Metadata) -> Result<Self, HlaeCaptureArtifactError> {
        if !metadata.is_file() || is_link(metadata) {
            return invalid(format!("unexpected non-file take artifact: {name}"));
        }
        Ok(Self {
            name,
            byte_length: metadata.len(),
            modified_at: metadata.modified()?,
        })
    }
}

/// Observes a managed take without opening any frame or audio data.
///
/// # Errors
///
/// Rejects invalid expectations, unsafe paths, unexpected names and excess
/// streams or frames. Gaps and incomplete writes are checked after polling.
pub fn snapshot_hlae_take(
    managed_output_root: &Path,
    reported_take_directory: &Path,
    expectation: HlaeTakeExpectation,
) -> Result<HlaeTakeSnapshot, HlaeCaptureArtifactError> {
    validate_expectation(expectation)?;
    let managed_root = checked_directory(managed_output_root)?;
    let directory = checked_directory(reported_take_directory)?;
    if directory == managed_root || !directory.starts_with(&managed_root) {
        return invalid("take directory must be a strict descendant of the managed root");
    }

    let mut root = StreamSnapshot {
        directory: directory.clone(),
        frames: Vec::new(),
    };
    let mut streams = BTreeMap::new();
    let mut audio = None;
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        let name = artifact_name(&entry)?;
        if metadata.is_dir() && !is_link(&metadata) {
            if streams.len() >= MAX_NAMED_STREAMS {
                return invalid("HLAE take contains too many streams");
            }
            if name.is_empty() || name == "." || name == ".." || name.len() > 64 {
                return invalid(format!("invalid HLAE stream name: {name:?}"));
            }
            let mut stream = StreamSnapshot {
                directory: entry.path(),
                frames: Vec::new(),
            };
            for frame in fs::read_dir(&stream.directory)? {
                let frame = frame?;
                let file = FileSnapshot::read(artifact_name(&frame)?, &frame.metadata()?)?;
                stream.push(&name, file, expectation.maximum_frames)?;
            }
            stream.frames.sort_unstable_by_key(|frame| frame.index);
            if streams.insert(name, stream).is_some() {
                return invalid("duplicate HLAE stream");
            }
        } else {
            let file = FileSnapshot::read(name, &metadata)?;
            if file.name == "audio.wav" {
                if audio.replace(file).is_some() {
                    return invalid("duplicate audio.wav artifact");
                }
            } else {
                root.push("screen", file, expectation.maximum_frames)?;
            }
        }
    }
    if !root.frames.is_empty() {
        root.frames.sort_unstable_by_key(|frame| frame.index);
        if streams.insert("screen".to_owned(), root).is_some() {
            return invalid("duplicate screen stream");
        }
    }
    Ok(HlaeTakeSnapshot {
        directory,
        streams,
        audio,
    })
}

impl StreamSnapshot {
    fn push(
        &mut self,
        stream: &str,
        file: FileSnapshot,
        maximum_frames: usize,
    ) -> Result<(), HlaeCaptureArtifactError> {
        let name = &file.name;
        let (stem, format) = match name.rsplit_once('.') {
            Some((stem, "tga")) => (stem, FrameFormat::Tga),
            Some((stem, "exr")) if stream == "vibeDepth" => (stem, FrameFormat::Exr),
            _ => return invalid(format!("unexpected take artifact: {name} in {stream}")),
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
        if self
            .frames
            .first()
            .is_some_and(|first| first.format != format)
        {
            return invalid(format!("mixed image formats in HLAE {stream} stream"));
        }
        if self.frames.len() >= maximum_frames {
            return invalid(format!(
                "HLAE {stream} stream exceeds the {maximum_frames} frame limit"
            ));
        }
        self.frames.push(FrameSnapshot {
            index,
            format,
            file,
        });
        Ok(())
    }
}

fn artifact_name(entry: &fs::DirEntry) -> Result<String, HlaeCaptureArtifactError> {
    entry
        .file_name()
        .into_string()
        .map_err(|_| HlaeCaptureArtifactError::Invalid("take artifact names must be UTF-8".into()))
}

fn checked_directory(path: &Path) -> Result<PathBuf, HlaeCaptureArtifactError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return invalid(format!(
            "expected a regular non-link directory: {}",
            path.display()
        ));
    }
    Ok(dunce::canonicalize(path)?)
}

pub(super) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}
