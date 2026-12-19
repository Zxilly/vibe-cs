use std::{
    io::{Read, Seek, SeekFrom},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr,
};

use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Media::MediaFoundation::{
            CODECAPI_AVEncMPVDefaultBPictureCount, IMFAttributes, IMFMediaBuffer, IMFMediaType,
            IMFSinkWriter, MF_MT_AAC_PAYLOAD_TYPE, MF_MT_ALL_SAMPLES_INDEPENDENT,
            MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
            MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
            MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FIXED_SIZE_SAMPLES, MF_MT_FRAME_RATE,
            MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
            MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
            MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
            MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING, MF_VERSION,
            MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateAttributes, MFCreateMediaType,
            MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Audio,
            MFMediaType_Video, MFNominalRange_0_255, MFNominalRange_16_235, MFSTARTUP_FULL,
            MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32,
            MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
            MFVideoTransferMatrix_BT709, eAVEncH264VProfile_Main,
        },
        Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{Error, PCWSTR},
};

use super::{
    timing::sample_boundary_100ns,
    types::{MediaFoundationSampleTiming, NativeMp4VideoConfig, NativePcmWavInfo},
    writer::NativeMp4AudioSource,
};
use crate::{PlatformError, PlatformResult};

pub(super) struct WriterState {
    sink_writer: IMFSinkWriter,
    video_stream_index: u32,
    audio_stream_index: Option<u32>,
    _runtime: MediaFoundationRuntime,
}

impl std::fmt::Debug for WriterState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WriterState")
            .field("video_stream_index", &self.video_stream_index)
            .field("audio_stream_index", &self.audio_stream_index)
            .finish_non_exhaustive()
    }
}

impl WriterState {
    pub(super) fn create(
        temporary_path: &Path,
        config: NativeMp4VideoConfig,
        audio: Option<NativePcmWavInfo>,
    ) -> PlatformResult<Self> {
        let runtime = MediaFoundationRuntime::start()?;
        let wide_path = wide_path(temporary_path)?;
        let attributes = create_writer_attributes()?;
        // SAFETY: the path is NUL terminated and lives for the call. Null
        // byte-stream delegates file creation to the sink writer.
        let sink_writer = unsafe {
            MFCreateSinkWriterFromURL(PCWSTR(wide_path.as_ptr()), None, Some(&attributes))
        }
        .map_err(|error| mf_error("creating the MP4 sink writer", &error))?;

        let output_type =
            create_video_media_type(MFVideoFormat_H264, config, Some(config.target_bitrate_bps))?;
        // SAFETY: the media type remains valid for the COM call.
        let video_stream_index = unsafe { sink_writer.AddStream(&output_type) }
            .map_err(|error| mf_error("adding the H.264 output stream", &error))?;

        let input_type = create_video_media_type(MFVideoFormat_RGB32, config, None)?;
        let stride = config.width.checked_mul(4).ok_or_else(|| {
            PlatformError::InvalidInput("RGB32 input stride overflowed".to_owned())
        })?;
        // SAFETY: attributes are set before writing begins.
        unsafe { input_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, stride) }
            .map_err(|error| mf_error("setting the RGB32 input stride", &error))?;
        let encoding_parameters = create_encoding_parameters()?;
        // SAFETY: both media types and the writer are alive for the call.
        unsafe {
            sink_writer.SetInputMediaType(
                video_stream_index,
                &input_type,
                Some(&encoding_parameters),
            )
        }
        .map_err(|error| mf_error("selecting the RGB32 input media type", &error))?;
        let audio_stream_index = audio
            .map(|info| configure_audio_stream(&sink_writer, info))
            .transpose()?;
        // SAFETY: the writer has one completely configured stream.
        unsafe { sink_writer.BeginWriting() }
            .map_err(|error| mf_error("beginning MP4 writing", &error))?;

        Ok(Self {
            sink_writer,
            video_stream_index,
            audio_stream_index,
            _runtime: runtime,
        })
    }

    pub(super) fn write_bgra_frame(
        &self,
        frame: &[u8],
        timing: MediaFoundationSampleTiming,
    ) -> PlatformResult<()> {
        let byte_length = u32::try_from(frame.len()).map_err(|_| {
            PlatformError::InvalidInput("BGRA frame exceeds Media Foundation limits".to_owned())
        })?;
        // SAFETY: requests an owned Media Foundation memory buffer.
        let buffer = unsafe { MFCreateMemoryBuffer(byte_length) }
            .map_err(|error| mf_error("allocating a video sample buffer", &error))?;
        copy_frame_to_buffer(&buffer, frame)?;
        // SAFETY: creates a fresh owned sample.
        let sample = unsafe { MFCreateSample() }
            .map_err(|error| mf_error("creating a video sample", &error))?;
        // SAFETY: buffer and sample remain valid through the write call.
        unsafe { sample.AddBuffer(&buffer) }
            .map_err(|error| mf_error("attaching the video sample buffer", &error))?;
        let presentation_time = i64::try_from(timing.presentation_time_100ns).map_err(|_| {
            PlatformError::InvalidInput("video sample timestamp exceeds i64".to_owned())
        })?;
        let duration = i64::try_from(timing.duration_100ns).map_err(|_| {
            PlatformError::InvalidInput("video sample duration exceeds i64".to_owned())
        })?;
        // SAFETY: timing is validated by the public rational timing plan.
        unsafe { sample.SetSampleTime(presentation_time) }
            .map_err(|error| mf_error("assigning video sample time", &error))?;
        unsafe { sample.SetSampleDuration(duration) }
            .map_err(|error| mf_error("assigning video sample duration", &error))?;
        // SAFETY: the stream is configured and writing has begun.
        unsafe {
            self.sink_writer
                .WriteSample(self.video_stream_index, &sample)
        }
        .map_err(|error| mf_error("encoding a video sample", &error))
    }

    pub(super) fn write_pcm_audio(
        &self,
        audio: &mut NativeMp4AudioSource,
        cancellation: &crate::ProcessCancellation,
    ) -> PlatformResult<()> {
        const PCM_CHUNK_SAMPLE_FRAMES: usize = 4_096;
        let stream_index = self.audio_stream_index.ok_or_else(|| {
            PlatformError::Windows("MP4 writer has no configured AAC stream".to_owned())
        })?;
        let block_alignment = usize::from(audio.wav.info.channel_count) * 2;
        let output_sample_frames = audio.timing.output_sample_frame_count;
        audio
            .wav
            .file
            .seek(SeekFrom::Start(audio.wav.data_offset))
            .map_err(|error| crate::io_error("seeking PCM WAV data", &audio.wav.path, error))?;

        let mut bytes = vec![0_u8; PCM_CHUNK_SAMPLE_FRAMES * block_alignment];
        let mut output_frame = 0_u64;
        while output_frame < output_sample_frames {
            if cancellation.is_cancelled() {
                return Err(PlatformError::Cancelled { process_id: None });
            }
            let chunk_frames = (output_sample_frames - output_frame)
                .min(u64::try_from(PCM_CHUNK_SAMPLE_FRAMES).expect("constant fits u64"));
            let chunk_bytes = usize::try_from(chunk_frames)
                .ok()
                .and_then(|frames| frames.checked_mul(block_alignment))
                .ok_or_else(|| {
                    PlatformError::InvalidInput("PCM audio chunk length overflowed".to_owned())
                })?;
            let source_remaining = audio
                .wav
                .info
                .sample_frame_count
                .saturating_sub(output_frame);
            let source_frames = chunk_frames.min(source_remaining);
            let source_bytes = usize::try_from(source_frames)
                .ok()
                .and_then(|frames| frames.checked_mul(block_alignment))
                .ok_or_else(|| {
                    PlatformError::InvalidInput("PCM source chunk length overflowed".to_owned())
                })?;
            audio
                .wav
                .file
                .read_exact(&mut bytes[..source_bytes])
                .map_err(|error| crate::io_error("reading PCM WAV data", &audio.wav.path, error))?;
            bytes[source_bytes..chunk_bytes].fill(0);
            let presentation_time =
                sample_boundary_100ns(output_frame, audio.wav.info.sample_rate_hz)?;
            let next_time =
                sample_boundary_100ns(output_frame + chunk_frames, audio.wav.info.sample_rate_hz)?;
            self.write_pcm_sample(
                stream_index,
                &bytes[..chunk_bytes],
                presentation_time,
                next_time - presentation_time,
            )?;
            output_frame += chunk_frames;
        }
        Ok(())
    }

    fn write_pcm_sample(
        &self,
        stream_index: u32,
        pcm: &[u8],
        presentation_time_100ns: u64,
        duration_100ns: u64,
    ) -> PlatformResult<()> {
        let byte_length = u32::try_from(pcm.len()).map_err(|_| {
            PlatformError::InvalidInput("PCM sample exceeds Media Foundation limits".to_owned())
        })?;
        // SAFETY: requests an owned Media Foundation memory buffer.
        let buffer = unsafe { MFCreateMemoryBuffer(byte_length) }
            .map_err(|error| mf_error("allocating an audio sample buffer", &error))?;
        copy_frame_to_buffer(&buffer, pcm)?;
        // SAFETY: creates a fresh owned sample.
        let sample = unsafe { MFCreateSample() }
            .map_err(|error| mf_error("creating an audio sample", &error))?;
        unsafe { sample.AddBuffer(&buffer) }
            .map_err(|error| mf_error("attaching the audio sample buffer", &error))?;
        let presentation_time = i64::try_from(presentation_time_100ns)
            .map_err(|_| PlatformError::InvalidInput("audio timestamp exceeds i64".to_owned()))?;
        let duration = i64::try_from(duration_100ns)
            .map_err(|_| PlatformError::InvalidInput("audio duration exceeds i64".to_owned()))?;
        unsafe { sample.SetSampleTime(presentation_time) }
            .map_err(|error| mf_error("assigning audio sample time", &error))?;
        unsafe { sample.SetSampleDuration(duration) }
            .map_err(|error| mf_error("assigning audio sample duration", &error))?;
        unsafe { self.sink_writer.WriteSample(stream_index, &sample) }
            .map_err(|error| mf_error("encoding an audio sample", &error))
    }

    pub(super) fn finalize(self) -> PlatformResult<()> {
        // SAFETY: finalizes the active sink writer exactly once. COM object
        // destruction and MF shutdown follow when this value is consumed.
        unsafe { self.sink_writer.Finalize() }
            .map_err(|error| mf_error("finalizing the MP4 sink writer", &error))
    }
}

pub(super) struct MediaFoundationRuntime {
    com_uninitialize: bool,
}

impl MediaFoundationRuntime {
    pub(super) fn start() -> PlatformResult<Self> {
        // SAFETY: initializes COM for the current synchronous worker thread.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_uninitialize = if result.is_ok() {
            true
        } else if result == RPC_E_CHANGED_MODE {
            false
        } else {
            return Err(mf_error(
                "initializing COM for Media Foundation",
                &Error::from(result),
            ));
        };
        // SAFETY: starts Media Foundation for this process. The guard
        // balances a successful startup with shutdown.
        if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
            if com_uninitialize {
                // SAFETY: balances this function's successful CoInitializeEx.
                unsafe { CoUninitialize() };
            }
            return Err(mf_error("starting Media Foundation", &error));
        }
        Ok(Self { com_uninitialize })
    }
}

impl Drop for MediaFoundationRuntime {
    fn drop(&mut self) {
        // SAFETY: balances this guard's successful MFStartup.
        let _ = unsafe { MFShutdown() };
        if self.com_uninitialize {
            // SAFETY: balances this guard's successful CoInitializeEx.
            unsafe { CoUninitialize() };
        }
    }
}

fn create_writer_attributes() -> PlatformResult<IMFAttributes> {
    let mut attributes = None;
    // SAFETY: receives one owned attributes COM interface.
    unsafe { MFCreateAttributes(&raw mut attributes, 2) }
        .map_err(|error| mf_error("creating MP4 sink writer attributes", &error))?;
    let attributes = attributes.ok_or_else(|| {
        PlatformError::Windows("Media Foundation returned no sink writer attributes".to_owned())
    })?;
    // Hardware transforms are allowed, not required. This never claims that
    // the selected encoder is hardware-backed.
    unsafe { attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1) }
        .map_err(|error| mf_error("allowing hardware transforms", &error))?;
    unsafe { attributes.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1) }
        .map_err(|error| mf_error("disabling sink writer throttling", &error))?;
    Ok(attributes)
}

fn create_encoding_parameters() -> PlatformResult<IMFAttributes> {
    let mut attributes = None;
    // SAFETY: receives one owned attributes COM interface.
    unsafe { MFCreateAttributes(&raw mut attributes, 1) }
        .map_err(|error| mf_error("creating H.264 encoding parameters", &error))?;
    let attributes = attributes.ok_or_else(|| {
        PlatformError::Windows("Media Foundation returned no H.264 encoding parameters".to_owned())
    })?;
    // Prevent B-frame reordering so compressed MP4 PTS is deterministic
    // and monotonic for timeline validation and clip seeking.
    unsafe { attributes.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0) }
        .map_err(|error| mf_error("disabling H.264 B frames", &error))?;
    Ok(attributes)
}

fn configure_audio_stream(
    sink_writer: &IMFSinkWriter,
    info: NativePcmWavInfo,
) -> PlatformResult<u32> {
    let output_type = create_audio_media_type(MFAudioFormat_AAC, info, true)?;
    // SAFETY: the media type remains alive for the COM call.
    let stream_index = unsafe { sink_writer.AddStream(&output_type) }
        .map_err(|error| mf_error("adding the AAC output stream", &error))?;
    let input_type = create_audio_media_type(MFAudioFormat_PCM, info, false)?;
    // SAFETY: input and writer remain alive for the synchronous call.
    unsafe { sink_writer.SetInputMediaType(stream_index, &input_type, None) }
        .map_err(|error| mf_error("selecting the PCM input media type", &error))?;
    Ok(stream_index)
}

fn create_audio_media_type(
    subtype: windows::core::GUID,
    info: NativePcmWavInfo,
    encoded: bool,
) -> PlatformResult<IMFMediaType> {
    // SAFETY: creates a fresh owned media type.
    let media_type = unsafe { MFCreateMediaType() }
        .map_err(|error| mf_error("creating an audio media type", &error))?;
    let block_alignment = u32::from(info.channel_count) * 2;
    let configure = || -> windows::core::Result<()> {
        // SAFETY: all attributes are set before offering the type.
        unsafe {
            media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            media_type.SetGUID(&MF_MT_SUBTYPE, &raw const subtype)?;
            media_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            media_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, info.sample_rate_hz)?;
            media_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(info.channel_count))?;
            if encoded {
                // 160 kbit/s AAC-LC is supported for mono and stereo by the
                // built-in Microsoft encoder at both accepted sample rates.
                media_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20_000)?;
                media_type.SetUINT32(&MF_MT_AVG_BITRATE, 160_000)?;
                media_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
                media_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
                media_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 0)?;
            } else {
                media_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_alignment)?;
                media_type.SetUINT32(
                    &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                    info.sample_rate_hz * block_alignment,
                )?;
                media_type.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
                media_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            }
        }
        Ok(())
    };
    configure().map_err(|error| mf_error("configuring an audio media type", &error))?;
    Ok(media_type)
}

fn create_video_media_type(
    subtype: windows::core::GUID,
    config: NativeMp4VideoConfig,
    target_bitrate_bps: Option<u32>,
) -> PlatformResult<IMFMediaType> {
    // SAFETY: creates a fresh owned media type.
    let media_type = unsafe { MFCreateMediaType() }
        .map_err(|error| mf_error("creating a video media type", &error))?;
    let frame_size = pack_ratio(config.width, config.height);
    let frame_rate = pack_ratio(config.frame_rate.numerator, config.frame_rate.denominator);
    let pixel_aspect = pack_ratio(1, 1);
    let configure = || -> windows::core::Result<()> {
        // SAFETY: all attributes are assigned before the type is offered to
        // the writer; ratio attributes use Media Foundation's packed UINT64 form.
        unsafe {
            media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media_type.SetGUID(&MF_MT_SUBTYPE, &raw const subtype)?;
            media_type.SetUINT64(&MF_MT_FRAME_SIZE, frame_size)?;
            media_type.SetUINT64(&MF_MT_FRAME_RATE, frame_rate)?;
            media_type.SetUINT32(
                &MF_MT_INTERLACE_MODE,
                MFVideoInterlace_Progressive.0.cast_unsigned(),
            )?;
            media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pixel_aspect)?;
            // Frame captures are full-range RGB. Carry the matrix and range into
            // the recording so the editor decodes YUV with the same coefficients.
            media_type.SetUINT32(
                &MF_MT_VIDEO_PRIMARIES,
                MFVideoPrimaries_BT709.0.cast_unsigned(),
            )?;
            media_type.SetUINT32(
                &MF_MT_TRANSFER_FUNCTION,
                MFVideoTransFunc_709.0.cast_unsigned(),
            )?;
            if let Some(target_bitrate_bps) = target_bitrate_bps {
                media_type.SetUINT32(
                    &MF_MT_YUV_MATRIX,
                    MFVideoTransferMatrix_BT709.0.cast_unsigned(),
                )?;
                media_type.SetUINT32(
                    &MF_MT_VIDEO_NOMINAL_RANGE,
                    MFNominalRange_16_235.0.cast_unsigned(),
                )?;
                media_type.SetUINT32(&MF_MT_AVG_BITRATE, target_bitrate_bps)?;
                media_type.SetUINT32(
                    &MF_MT_MPEG2_PROFILE,
                    eAVEncH264VProfile_Main.0.cast_unsigned(),
                )?;
            } else {
                media_type.SetUINT32(
                    &MF_MT_VIDEO_NOMINAL_RANGE,
                    MFNominalRange_0_255.0.cast_unsigned(),
                )?;
            }
        }
        Ok(())
    };
    configure().map_err(|error| mf_error("configuring a video media type", &error))?;
    Ok(media_type)
}

fn copy_frame_to_buffer(buffer: &IMFMediaBuffer, frame: &[u8]) -> PlatformResult<()> {
    let mut destination = ptr::null_mut();
    let mut maximum_length = 0;
    // SAFETY: output pointers are valid; successful Lock is balanced below.
    unsafe { buffer.Lock(&raw mut destination, Some(&raw mut maximum_length), None) }
        .map_err(|error| mf_error("locking a video sample buffer", &error))?;
    let copy_result =
        if destination.is_null() || usize::try_from(maximum_length).unwrap_or(0) < frame.len() {
            Err(PlatformError::Windows(
                "Media Foundation returned an undersized video sample buffer".to_owned(),
            ))
        } else {
            // SAFETY: Lock guarantees at least maximum_length writable bytes,
            // checked above to cover the exact source slice.
            unsafe { ptr::copy_nonoverlapping(frame.as_ptr(), destination, frame.len()) };
            Ok(())
        };
    // SAFETY: balances the successful Lock regardless of copy outcome.
    let unlock_result = unsafe { buffer.Unlock() }
        .map_err(|error| mf_error("unlocking a video sample buffer", &error));
    copy_result?;
    unlock_result?;
    // SAFETY: the copied bytes exactly match the sample payload.
    unsafe { buffer.SetCurrentLength(u32::try_from(frame.len()).expect("validated frame size")) }
        .map_err(|error| mf_error("setting video sample buffer length", &error))
}

pub(super) fn publish_new(source: &Path, destination: &Path) -> PlatformResult<()> {
    if destination.exists() {
        return Err(PlatformError::InvalidInput(format!(
            "native MP4 destination already exists: {}",
            destination.display()
        )));
    }
    let source_wide = wide_path(source)?;
    let destination_wide = wide_path(destination)?;
    // SAFETY: both NUL-terminated buffers live for the call. Without
    // REPLACE_EXISTING this cannot overwrite a concurrent destination.
    unsafe {
        MoveFileExW(
            PCWSTR(source_wide.as_ptr()),
            PCWSTR(destination_wide.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| PlatformError::Windows(format!("atomically publishing MP4: {error}")))
}

pub(super) fn wide_path(path: &Path) -> PlatformResult<Vec<u16>> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    if wide.len() > 32_768 || wide[..wide.len().saturating_sub(1)].contains(&0) {
        return Err(PlatformError::InvalidInput(
            "native MP4 path is too long or contains NUL".to_owned(),
        ));
    }
    Ok(wide)
}

const fn pack_ratio(numerator: u32, denominator: u32) -> u64 {
    (numerator as u64) << 32 | denominator as u64
}

pub(super) fn mf_error(operation: &str, error: &Error) -> PlatformError {
    PlatformError::Windows(format!(
        "{operation} failed (HRESULT {:#010x}): {error}",
        error.code().0.cast_unsigned()
    ))
}
