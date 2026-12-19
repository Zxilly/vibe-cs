use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    thread,
    time::Duration,
};

use vibe_cs_hlae::{
    HLAE_TAKE_MAX_FRAMES, HlaeTakeExpectation, decode_hlae_tga_bgra, inspect_hlae_take,
};
use vibe_cs_platform_windows::{
    NativeMp4VideoConfig, NativeMp4VideoInspection, NativeMp4VideoSummary, NativeMp4VideoWriter,
    PlatformError, ProcessCancellation, RationalFrameRate, inspect_native_h264_mp4,
    inspect_native_pcm_wav,
};

/// Complete input contract for encoding one application-managed HLAE take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlaeTakeMp4EncodeRequest {
    pub managed_output_root: PathBuf,
    pub take_directory: PathBuf,
    pub output_path: PathBuf,
    /// Exact unpublished MP4 path persisted by the caller for crash recovery.
    pub partial_output_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub target_bitrate_bps: u32,
    pub require_audio: bool,
    /// Per-plan frame budget derived before launch. This must be much tighter
    /// than the process-wide emergency ceiling for ordinary highlight jobs.
    pub maximum_frames: usize,
    /// Minimum acceptable frame count derived from the planned capture span.
    /// A clean but prematurely stopped take must never be published as success.
    pub minimum_frames: usize,
}

/// Read-back evidence returned only after the MP4 has been atomically published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlaeTakeMp4EncodeEvidence {
    pub summary: NativeMp4VideoSummary,
    pub inspection: NativeMp4VideoInspection,
}

/// Fail-closed errors from binding and encoding an HLAE take.
#[derive(Debug, thiserror::Error)]
pub enum HlaeTakeMp4EncodeError {
    #[error(transparent)]
    Capture(#[from] vibe_cs_hlae::HlaeCaptureArtifactError),
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error("HLAE frame decode pipeline failed: {0}")]
    DecodePipeline(String),
}

const MINIMUM_HLAE_DECODE_WORKERS: usize = 2;
const MAXIMUM_HLAE_DECODE_WORKERS: usize = 4;
const HLAE_DECODE_RESULT_POLL_INTERVAL: Duration = Duration::from_millis(10);

struct DecodedHlaeFrame {
    index: usize,
    result: Result<Vec<u8>, HlaeTakeMp4EncodeError>,
}

fn hlae_decode_worker_count() -> usize {
    thread::available_parallelism()
        .map_or(MINIMUM_HLAE_DECODE_WORKERS, usize::from)
        .clamp(MINIMUM_HLAE_DECODE_WORKERS, MAXIMUM_HLAE_DECODE_WORKERS)
}

/// Decodes a fixed sliding window in parallel, then exposes frames strictly in
/// input order. A replacement task is dispatched only after one frame has been
/// written, so decoding, queued results, reordering, and the active write share
/// one `worker_count`-frame memory budget.
pub(super) fn decode_hlae_frames_ordered<Decode, Write>(
    frame_paths: &[PathBuf],
    worker_count: usize,
    cancellation: &ProcessCancellation,
    decode: &Decode,
    mut write: Write,
) -> Result<(), HlaeTakeMp4EncodeError>
where
    Decode: Fn(usize, &Path) -> Result<Vec<u8>, HlaeTakeMp4EncodeError> + Sync,
    Write: FnMut(usize, Vec<u8>) -> Result<(), HlaeTakeMp4EncodeError>,
{
    if !(MINIMUM_HLAE_DECODE_WORKERS..=MAXIMUM_HLAE_DECODE_WORKERS).contains(&worker_count) {
        return Err(HlaeTakeMp4EncodeError::DecodePipeline(format!(
            "worker count must be between {MINIMUM_HLAE_DECODE_WORKERS} and {MAXIMUM_HLAE_DECODE_WORKERS}"
        )));
    }
    if frame_paths.is_empty() {
        return Ok(());
    }
    if cancellation.is_cancelled() {
        return Err(PlatformError::Cancelled { process_id: None }.into());
    }

    let stop = AtomicBool::new(false);
    let (task_sender, task_receiver) = sync_channel::<usize>(worker_count);
    let task_receiver = Mutex::new(task_receiver);
    let (result_sender, result_receiver) = sync_channel::<DecodedHlaeFrame>(worker_count);

    thread::scope(|scope| {
        let mut workers = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let result_sender = result_sender.clone();
            let task_receiver = &task_receiver;
            let stop = &stop;
            workers.push(scope.spawn(move || {
                loop {
                    if stop.load(Ordering::Acquire) || cancellation.is_cancelled() {
                        return;
                    }
                    let task = {
                        let Ok(receiver) = task_receiver.lock() else {
                            return;
                        };
                        receiver.recv()
                    };
                    let Ok(index) = task else {
                        return;
                    };
                    if stop.load(Ordering::Acquire) || cancellation.is_cancelled() {
                        return;
                    }
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        decode(index, &frame_paths[index])
                    }))
                    .unwrap_or_else(|_| {
                        Err(HlaeTakeMp4EncodeError::DecodePipeline(format!(
                            "worker panicked while decoding frame {index}"
                        )))
                    });
                    if result.is_err() {
                        stop.store(true, Ordering::Release);
                    }
                    if cancellation.is_cancelled()
                        || result_sender
                            .send(DecodedHlaeFrame { index, result })
                            .is_err()
                    {
                        return;
                    }
                }
            }));
        }
        drop(result_sender);

        let operation = (|| {
            let initially_dispatched = worker_count.min(frame_paths.len());
            for index in 0..initially_dispatched {
                task_sender.send(index).map_err(|_| {
                    HlaeTakeMp4EncodeError::DecodePipeline(
                        "all decoder workers stopped before accepting the initial frame window"
                            .to_owned(),
                    )
                })?;
            }
            let mut next_to_dispatch = initially_dispatched;
            let mut next_to_write = 0_usize;
            let mut completed_out_of_order = BTreeMap::new();

            while next_to_write < frame_paths.len() {
                if cancellation.is_cancelled() {
                    return Err(PlatformError::Cancelled { process_id: None }.into());
                }
                let decoded = match result_receiver.recv_timeout(HLAE_DECODE_RESULT_POLL_INTERVAL) {
                    Ok(decoded) => decoded,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        if cancellation.is_cancelled() {
                            return Err(PlatformError::Cancelled { process_id: None }.into());
                        }
                        return Err(HlaeTakeMp4EncodeError::DecodePipeline(
                            "all decoder workers stopped before the sequence completed".to_owned(),
                        ));
                    }
                };
                let frame = decoded.result?;
                if completed_out_of_order
                    .insert(decoded.index, frame)
                    .is_some()
                {
                    return Err(HlaeTakeMp4EncodeError::DecodePipeline(format!(
                        "decoder returned frame {} more than once",
                        decoded.index
                    )));
                }

                while let Some(frame) = completed_out_of_order.remove(&next_to_write) {
                    if cancellation.is_cancelled() {
                        return Err(PlatformError::Cancelled { process_id: None }.into());
                    }
                    write(next_to_write, frame)?;
                    next_to_write += 1;
                    if next_to_dispatch < frame_paths.len() {
                        task_sender.send(next_to_dispatch).map_err(|_| {
                            HlaeTakeMp4EncodeError::DecodePipeline(
                                "all decoder workers stopped before accepting the next frame"
                                    .to_owned(),
                            )
                        })?;
                        next_to_dispatch += 1;
                    }
                }
            }
            Ok(())
        })();

        stop.store(true, Ordering::Release);
        drop(task_sender);
        drop(result_receiver);
        let mut worker_panicked = false;
        for worker in workers {
            worker_panicked |= worker.join().is_err();
        }
        if worker_panicked && operation.is_ok() {
            return Err(HlaeTakeMp4EncodeError::DecodePipeline(
                "decoder worker panicked".to_owned(),
            ));
        }
        operation
    })
}

/// Streams the validated screen sequence from one HLAE take into the native
/// Windows MP4 path. Additional named render-pass streams are validated at the
/// same boundary and remain available to diagnostics, but are not part of the
/// final screen MP4.
///
/// This boundary accepts only a stable, fully flushed take. HLAE's `recordEnd`
/// callback alone is not proof that `endmovie` has finished flushing. The
/// session finalizer must establish that condition before calling `encode`.
#[derive(Debug, Default)]
pub struct RuntimeHlaeSequenceEncoder;

impl RuntimeHlaeSequenceEncoder {
    /// Encodes one take without overwriting an existing destination.
    ///
    /// # Errors
    ///
    /// Returns an error before publication if take validation, cancellation,
    /// native encoding, or read-back verification fails.
    pub fn encode(
        request: &HlaeTakeMp4EncodeRequest,
        cancellation: &ProcessCancellation,
    ) -> Result<HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeError> {
        if cancellation.is_cancelled() {
            return Err(PlatformError::Cancelled { process_id: None }.into());
        }
        if request.maximum_frames == 0 || request.maximum_frames > HLAE_TAKE_MAX_FRAMES {
            return Err(PlatformError::InvalidInput(
                "HLAE take frame budget is outside the bounded range".to_owned(),
            )
            .into());
        }
        if request.minimum_frames == 0 || request.minimum_frames > request.maximum_frames {
            return Err(PlatformError::InvalidInput(
                "HLAE take minimum frame requirement is outside the bounded range".to_owned(),
            )
            .into());
        }
        let inventory = inspect_hlae_take(
            &request.managed_output_root,
            &request.take_directory,
            HlaeTakeExpectation {
                width: request.width,
                height: request.height,
                require_audio: request.require_audio,
                maximum_frames: request.maximum_frames,
            },
        )?;
        if inventory.frames.len() < request.minimum_frames {
            return Err(PlatformError::InvalidInput(format!(
                "HLAE take ended early with {} frames; at least {} were required",
                inventory.frames.len(),
                request.minimum_frames
            ))
            .into());
        }
        let frame_count = u64::try_from(inventory.frames.len()).map_err(|_| {
            PlatformError::InvalidInput("HLAE frame count is unsupported".to_owned())
        })?;
        let frame_rate = if request.require_audio {
            let wav = inventory.audio_wav.as_deref().ok_or_else(|| {
                PlatformError::InvalidInput("validated HLAE take has no audio.wav".to_owned())
            })?;
            let info = inspect_native_pcm_wav(wav)?;
            take_frame_rate(
                request.fps,
                frame_count,
                info.sample_rate_hz,
                info.sample_frame_count,
            )?
        } else {
            RationalFrameRate {
                numerator: request.fps,
                denominator: 1,
            }
        };
        let config = NativeMp4VideoConfig {
            width: request.width,
            height: request.height,
            frame_count,
            frame_rate,
            target_bitrate_bps: request.target_bitrate_bps,
        };
        let mut writer = if request.require_audio {
            let wav = inventory.audio_wav.as_deref().ok_or_else(|| {
                PlatformError::InvalidInput("validated HLAE take has no audio.wav".to_owned())
            })?;
            NativeMp4VideoWriter::create_with_pcm_wav_at_temporary_path(
                &request.output_path,
                &request.partial_output_path,
                config,
                wav,
            )?
        } else {
            NativeMp4VideoWriter::create_at_temporary_path(
                &request.output_path,
                &request.partial_output_path,
                config,
            )?
        };
        decode_hlae_frames_ordered(
            &inventory.frames,
            hlae_decode_worker_count(),
            cancellation,
            &|_index, frame_path| {
                decode_hlae_tga_bgra(frame_path, request.width, request.height).map_err(Into::into)
            },
            |_index, frame| {
                writer
                    .write_bgra_frame(&frame, cancellation)
                    .map(|_| ())
                    .map_err(Into::into)
            },
        )?;
        let mut summary = writer.finish(cancellation)?;
        let published_identity =
            dunce::canonicalize(&summary.output_path).map_err(|error| PlatformError::Io {
                operation: "canonicalizing native HLAE MP4 output",
                path: summary.output_path.clone(),
                source: error,
            })?;
        let requested_identity =
            dunce::canonicalize(&request.output_path).map_err(|error| PlatformError::Io {
                operation: "canonicalizing requested HLAE MP4 output",
                path: request.output_path.clone(),
                source: error,
            })?;
        if published_identity != requested_identity {
            return Err(PlatformError::InvalidInput(
                "native encoder published a different MP4 identity than the requested output"
                    .to_owned(),
            )
            .into());
        }
        summary.output_path.clone_from(&request.output_path);
        let inspection = inspect_native_h264_mp4(&summary.output_path)?;
        Ok(HlaeTakeMp4EncodeEvidence {
            summary,
            inspection,
        })
    }
}

pub(super) fn take_frame_rate(
    fps: u32,
    frame_count: u64,
    sample_rate_hz: u32,
    sample_frame_count: u64,
) -> Result<RationalFrameRate, PlatformError> {
    if frame_count == 0 || sample_frame_count == 0 {
        return Err(PlatformError::InvalidInput(
            "HLAE audio-matched frame rate is empty".to_owned(),
        ));
    }
    // The last WAV buffer need not end exactly on a video boundary. Retiming
    // every frame to this fractional tail causes the timeline to drop or repeat
    // a frame. The writer already trims or pads only the end of the PCM track.
    let video = u128::from(sample_rate_hz) * u128::from(frame_count);
    let audio = u128::from(sample_frame_count) * u128::from(fps);
    if video.abs_diff(audio) <= u128::from(sample_rate_hz) {
        return Ok(RationalFrameRate {
            numerator: fps,
            denominator: 1,
        });
    }
    // A larger discrepancy can represent dropped source images. Preserve
    // the full recorded audio duration in that case.
    let milli_fps = u64::from(sample_rate_hz)
        .checked_mul(frame_count)
        .and_then(|value| value.checked_mul(1_000))
        .and_then(|value| value.checked_add(sample_frame_count / 2))
        .map(|value| value / sample_frame_count)
        .ok_or_else(|| {
            PlatformError::InvalidInput("HLAE audio-matched frame rate overflow".to_owned())
        })?;
    let divisor = greatest_common_divisor(milli_fps, 1_000);
    Ok(RationalFrameRate {
        numerator: u32::try_from(milli_fps / divisor).map_err(|_| {
            PlatformError::InvalidInput(
                "HLAE audio-matched frame-rate numerator is unsupported".to_owned(),
            )
        })?,
        denominator: u32::try_from(1_000 / divisor)
            .expect("a divisor of 1000 always produces a u32 denominator"),
    })
}

const fn greatest_common_divisor(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}
