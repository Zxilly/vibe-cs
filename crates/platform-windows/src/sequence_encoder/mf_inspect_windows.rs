use std::path::Path;

use windows::{
    Win32::Media::MediaFoundation::{
        IMFSourceReader, MF_E_INVALIDSTREAMNUMBER, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
        MF_MT_SUBTYPE, MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
        MF_SOURCE_READERF_ENDOFSTREAM, MFAudioFormat_AAC, MFCreateSourceReaderFromURL,
        MFVideoFormat_H264,
    },
    core::PCWSTR,
};

use super::{
    mf_writer_windows::{MediaFoundationRuntime, mf_error, wide_path},
    types::{MAX_SEQUENCE_FRAME_COUNT, NativeMp4VideoInspection, RationalFrameRate},
};
use crate::{PlatformError, PlatformResult};

pub(super) fn inspect(path: &Path) -> PlatformResult<NativeMp4VideoInspection> {
    let _runtime = MediaFoundationRuntime::start()?;
    let wide_path = source_reader_wide_path(path)?;
    // SAFETY: the NUL-terminated file path lives through the call.
    let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide_path.as_ptr()), None) }
        .map_err(|error| mf_error("opening finalized MP4 with Source Reader", &error))?;
    let stream_index = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0.cast_unsigned();
    // SAFETY: requests the first advertised native type for the video stream.
    let native_type = unsafe { reader.GetNativeMediaType(stream_index, 0) }
        .map_err(|error| mf_error("reading the finalized MP4 video type", &error))?;
    // SAFETY: reads a GUID-valued media-type attribute.
    let subtype = unsafe { native_type.GetGUID(&MF_MT_SUBTYPE) }
        .map_err(|error| mf_error("reading the finalized MP4 video subtype", &error))?;
    let (width, height) = unpack_ratio(
        unsafe { native_type.GetUINT64(&MF_MT_FRAME_SIZE) }
            .map_err(|error| mf_error("reading the finalized MP4 frame size", &error))?,
    );
    let (frame_rate_numerator, frame_rate_denominator) = unpack_ratio(
        unsafe { native_type.GetUINT64(&MF_MT_FRAME_RATE) }
            .map_err(|error| mf_error("reading the finalized MP4 frame rate", &error))?,
    );

    let mut sample_count = 0_u64;
    let mut first_presentation_time = None;
    let mut last_presentation_time = None;
    let mut video_duration = 0_i64;
    let mut timestamps_are_monotonic = true;
    loop {
        let mut stream_flags = 0_u32;
        let mut presentation_time = 0_i64;
        let mut sample = None;
        // SAFETY: all optional output pointers refer to initialized storage
        // that outlives the synchronous call.
        unsafe {
            reader.ReadSample(
                stream_index,
                0,
                None,
                Some(&raw mut stream_flags),
                Some(&raw mut presentation_time),
                Some(&raw mut sample),
            )
        }
        .map_err(|error| mf_error("reading a finalized MP4 video sample", &error))?;
        if let Some(sample) = sample {
            let sample_time = unsafe { sample.GetSampleTime() }.unwrap_or(presentation_time);
            let sample_duration = unsafe { sample.GetSampleDuration() }
                .map_err(|error| mf_error("reading finalized MP4 sample duration", &error))?;
            let sample_end = sample_time.checked_add(sample_duration).ok_or_else(|| {
                PlatformError::Windows("finalized MP4 sample timing overflowed".to_owned())
            })?;
            video_duration = video_duration.max(sample_end);
            if let Some(previous) = last_presentation_time {
                timestamps_are_monotonic &= sample_time >= previous;
            } else {
                first_presentation_time = Some(sample_time);
            }
            last_presentation_time = Some(sample_time);
            sample_count = sample_count.checked_add(1).ok_or_else(|| {
                PlatformError::Windows("finalized MP4 sample count overflowed".to_owned())
            })?;
            if sample_count > MAX_SEQUENCE_FRAME_COUNT {
                return Err(PlatformError::InvalidInput(format!(
                    "finalized MP4 exceeds the {MAX_SEQUENCE_FRAME_COUNT}-sample validation limit"
                )));
            }
        }
        if stream_flags & MF_SOURCE_READERF_ENDOFSTREAM.0.cast_unsigned() != 0 {
            break;
        }
    }
    let first_presentation_time_100ns = first_presentation_time.ok_or_else(|| {
        PlatformError::Windows("finalized MP4 contains no video samples".to_owned())
    })?;
    let audio_evidence = inspect_audio_stream(&reader)?;
    Ok(NativeMp4VideoInspection {
        video_subtype_is_h264: subtype == MFVideoFormat_H264,
        audio_stream_is_aac: audio_evidence
            .as_ref()
            .is_some_and(|evidence| evidence.subtype_is_aac),
        width,
        height,
        frame_rate: RationalFrameRate {
            numerator: frame_rate_numerator,
            denominator: frame_rate_denominator,
        },
        sample_count,
        audio_sample_count: audio_evidence
            .as_ref()
            .map_or(0, |evidence| evidence.sample_count),
        first_presentation_time_100ns,
        last_presentation_time_100ns: last_presentation_time
            .expect("first timestamp implies last timestamp"),
        video_duration_100ns: video_duration,
        audio_duration_100ns: audio_evidence
            .as_ref()
            .map_or(0, |evidence| evidence.duration_100ns),
        timestamps_are_monotonic,
        audio_timestamps_are_monotonic: audio_evidence
            .is_none_or(|evidence| evidence.timestamps_are_monotonic),
    })
}

#[derive(Debug, Clone, Copy)]
struct AudioInspection {
    subtype_is_aac: bool,
    sample_count: u64,
    duration_100ns: i64,
    timestamps_are_monotonic: bool,
}

fn inspect_audio_stream(reader: &IMFSourceReader) -> PlatformResult<Option<AudioInspection>> {
    let stream_index = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0.cast_unsigned();
    let native_type = match unsafe { reader.GetNativeMediaType(stream_index, 0) } {
        Ok(media_type) => media_type,
        Err(error) if error.code() == MF_E_INVALIDSTREAMNUMBER => return Ok(None),
        Err(error) => {
            return Err(mf_error("reading the finalized MP4 audio type", &error));
        }
    };
    let subtype = unsafe { native_type.GetGUID(&MF_MT_SUBTYPE) }
        .map_err(|error| mf_error("reading the finalized MP4 audio subtype", &error))?;
    let mut sample_count = 0_u64;
    let mut last_time = None;
    let mut duration = 0_i64;
    let mut timestamps_are_monotonic = true;
    loop {
        let mut stream_flags = 0_u32;
        let mut presentation_time = 0_i64;
        let mut sample = None;
        unsafe {
            reader.ReadSample(
                stream_index,
                0,
                None,
                Some(&raw mut stream_flags),
                Some(&raw mut presentation_time),
                Some(&raw mut sample),
            )
        }
        .map_err(|error| mf_error("reading a finalized MP4 audio sample", &error))?;
        if let Some(sample) = sample {
            let sample_time = unsafe { sample.GetSampleTime() }.unwrap_or(presentation_time);
            let sample_duration = unsafe { sample.GetSampleDuration() }
                .map_err(|error| mf_error("reading finalized AAC sample duration", &error))?;
            if let Some(previous) = last_time {
                timestamps_are_monotonic &= sample_time >= previous;
            }
            last_time = Some(sample_time);
            duration = duration.max(sample_time.checked_add(sample_duration).ok_or_else(|| {
                PlatformError::Windows("finalized AAC sample timing overflowed".to_owned())
            })?);
            sample_count = sample_count.checked_add(1).ok_or_else(|| {
                PlatformError::Windows("finalized AAC sample count overflowed".to_owned())
            })?;
            if sample_count > MAX_SEQUENCE_FRAME_COUNT {
                return Err(PlatformError::InvalidInput(format!(
                    "finalized AAC exceeds the {MAX_SEQUENCE_FRAME_COUNT}-sample validation limit"
                )));
            }
        }
        if stream_flags & MF_SOURCE_READERF_ENDOFSTREAM.0.cast_unsigned() != 0 {
            break;
        }
    }
    if sample_count == 0 {
        return Err(PlatformError::Windows(
            "finalized MP4 advertises AAC but contains no audio samples".to_owned(),
        ));
    }
    Ok(Some(AudioInspection {
        subtype_is_aac: subtype == MFAudioFormat_AAC,
        sample_count,
        duration_100ns: duration,
        timestamps_are_monotonic,
    }))
}

pub(super) fn source_reader_wide_path(path: &Path) -> PlatformResult<Vec<u16>> {
    use std::path::{Component, Prefix};

    let mut components = path.components();
    let source_path = match components.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::VerbatimDisk(drive) => {
                let drive = char::from(drive);
                if !drive.is_ascii_alphabetic() {
                    return Err(PlatformError::InvalidInput(
                        "native MP4 source has an invalid verbatim drive prefix".to_owned(),
                    ));
                }
                let mut local =
                    std::path::PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
                for component in components {
                    match component {
                        Component::RootDir | Component::CurDir => {}
                        Component::Normal(part) => local.push(part),
                        Component::ParentDir | Component::Prefix(_) => {
                            return Err(PlatformError::InvalidInput(
                                "native MP4 source contains an unsafe verbatim path component"
                                    .to_owned(),
                            ));
                        }
                    }
                }
                local
            }
            Prefix::Disk(_) => path.to_path_buf(),
            Prefix::VerbatimUNC(..) | Prefix::UNC(..) => {
                return Err(PlatformError::InvalidInput(
                    "native MP4 Source Reader does not accept network output paths".to_owned(),
                ));
            }
            Prefix::Verbatim(_) | Prefix::DeviceNS(_) => {
                return Err(PlatformError::InvalidInput(
                    "native MP4 Source Reader requires a local drive path".to_owned(),
                ));
            }
        },
        _ => {
            return Err(PlatformError::InvalidInput(
                "native MP4 Source Reader requires an absolute local drive path".to_owned(),
            ));
        }
    };
    wide_path(&source_path)
}

const fn unpack_ratio(packed: u64) -> (u32, u32) {
    let bytes = packed.to_be_bytes();
    (
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
    )
}
