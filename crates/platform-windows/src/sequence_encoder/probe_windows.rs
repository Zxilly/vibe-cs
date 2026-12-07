use std::{ffi::c_void, ptr};

use windows::{
    Win32::{
        Media::MediaFoundation::{
            IMFAttributes, MF_VERSION, MFAudioFormat_AAC, MFMediaType_Audio, MFMediaType_Video,
            MFSTARTUP_FULL, MFShutdown, MFStartup, MFT_CATEGORY_AUDIO_ENCODER,
            MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG, MFT_ENUM_FLAG_ALL, MFT_ENUM_FLAG_HARDWARE,
            MFT_ENUM_FLAG_SORTANDFILTER, MFT_REGISTER_TYPE_INFO, MFTEnum, MFVideoFormat_H264,
        },
        System::Com::CoTaskMemFree,
    },
    core::{Error, GUID},
};

use super::types::{HlaeSequenceEncoderCapabilityReport, HlaeSequenceEncoderProbeStatus};

#[derive(Debug, Clone, Copy)]
struct CandidateCounts {
    h264: u32,
    hardware_h264: u32,
    aac: u32,
}

struct MediaFoundationSession;

impl MediaFoundationSession {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: starts Media Foundation for this process; the guard always
        // balances a successful call with `MFShutdown`.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
        Ok(Self)
    }
}

impl Drop for MediaFoundationSession {
    fn drop(&mut self) {
        // SAFETY: this guard exists only after one successful `MFStartup`.
        let _ = unsafe { MFShutdown() };
    }
}

pub(super) fn probe() -> HlaeSequenceEncoderCapabilityReport {
    let session = match MediaFoundationSession::start() {
        Ok(session) => session,
        Err(error) => return failed_report(false, "starting Media Foundation", &error),
    };
    let counts = match enumerate_candidates() {
        Ok(counts) => counts,
        Err((operation, error)) => {
            drop(session);
            return failed_report(true, operation, &error);
        }
    };
    let status = if counts.h264 == 0 {
        HlaeSequenceEncoderProbeStatus::NoH264EncoderRegistered
    } else {
        HlaeSequenceEncoderProbeStatus::EncoderCandidatesRegistered
    };
    let detail = if counts.h264 == 0 {
        "Media Foundation started, but no registered H.264 encoder candidate was found".to_owned()
    } else {
        "Registered encoder candidates were found; this inventory probe does not perform an end-to-end MP4 encode"
            .to_owned()
    };
    HlaeSequenceEncoderCapabilityReport {
        status,
        media_foundation_started: true,
        registered_h264_encoder_count: counts.h264,
        registered_hardware_h264_encoder_count: counts.hardware_h264,
        registered_aac_encoder_count: counts.aac,
        end_to_end_mp4_encode_verified: false,
        detail,
    }
}

fn enumerate_candidates() -> Result<CandidateCounts, (&'static str, Error)> {
    let h264_output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let aac_output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Audio,
        guidSubtype: MFAudioFormat_AAC,
    };
    Ok(CandidateCounts {
        h264: enumerate_transform_count(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SORTANDFILTER,
            &h264_output,
        )
        .map_err(|error| ("enumerating H.264 encoders", error))?,
        hardware_h264: enumerate_transform_count(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            &h264_output,
        )
        .map_err(|error| ("enumerating hardware H.264 encoders", error))?,
        aac: enumerate_transform_count(
            MFT_CATEGORY_AUDIO_ENCODER,
            MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SORTANDFILTER,
            &aac_output,
        )
        .map_err(|error| ("enumerating AAC encoders", error))?,
    })
}

fn enumerate_transform_count(
    category: GUID,
    flags: MFT_ENUM_FLAG,
    output_type: &MFT_REGISTER_TYPE_INFO,
) -> windows::core::Result<u32> {
    let mut class_ids = ptr::null_mut::<GUID>();
    let mut count = 0;
    // SAFETY: output pointers are valid for the duration of the call. The
    // returned CoTaskMem buffer is released below without dereferencing it.
    let result = unsafe {
        MFTEnum(
            category,
            flags.0.cast_unsigned(),
            None,
            Some(ptr::from_ref(output_type)),
            None::<&IMFAttributes>,
            &raw mut class_ids,
            &raw mut count,
        )
    };
    if !class_ids.is_null() {
        // SAFETY: `MFTEnum` allocates this buffer with CoTaskMemAlloc and
        // transfers ownership to the caller, including on a zero count.
        unsafe { CoTaskMemFree(Some(class_ids.cast::<c_void>().cast_const())) };
    }
    result.map(|()| count)
}

fn failed_report(
    media_foundation_started: bool,
    operation: &str,
    error: &Error,
) -> HlaeSequenceEncoderCapabilityReport {
    HlaeSequenceEncoderCapabilityReport {
        status: HlaeSequenceEncoderProbeStatus::MediaFoundationUnavailable,
        media_foundation_started,
        registered_h264_encoder_count: 0,
        registered_hardware_h264_encoder_count: 0,
        registered_aac_encoder_count: 0,
        end_to_end_mp4_encode_verified: false,
        detail: format!(
            "{operation} failed (HRESULT {:#010x}): {error}",
            error.code().0.cast_unsigned()
        ),
    }
}
