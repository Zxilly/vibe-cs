use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use vibe_cs_platform_windows::{
    HlaeDiskSpaceEvidence, HlaeDiskSpacePreflightError, NativeMp4VideoInspection,
    NativeMp4VideoSummary, PlatformError, ProcessCancellation, RationalFrameRate, atomic_write_new,
};

use crate::{HlaeTakeMp4EncodeError, HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeRequest};

use super::super::backends::{HlaeSessionDiskPreflight, HlaeSessionEncoder, HlaeSessionProcess};

#[derive(Debug)]
pub(super) struct FakeProcess {
    pub(super) closed: Arc<AtomicBool>,
    pub(super) loader_exit_code: Option<u32>,
}

#[async_trait]
impl HlaeSessionProcess for FakeProcess {
    fn loader_process_id(&self) -> u32 {
        41
    }

    fn game_process_id(&self) -> u32 {
        std::process::id()
    }

    async fn wait_loader(
        &self,
        _cancellation: &ProcessCancellation,
    ) -> Result<vibe_cs_platform_windows::ProcessTreeExit, PlatformError> {
        if let Some(exit_code) = self.loader_exit_code {
            return Ok(vibe_cs_platform_windows::ProcessTreeExit {
                primary_process_id: 41,
                exit_code,
            });
        }
        futures_util::future::pending().await
    }

    fn close(self: Box<Self>) -> Result<(), PlatformError> {
        self.closed.store(true, Ordering::Release);
        Ok(())
    }
}

#[derive(Debug, Default)]
pub(super) struct FakeEncoder {
    pub(super) request: Mutex<Option<HlaeTakeMp4EncodeRequest>>,
}

impl HlaeSessionEncoder for FakeEncoder {
    fn encode(
        &self,
        request: &HlaeTakeMp4EncodeRequest,
        _cancellation: &ProcessCancellation,
    ) -> Result<HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeError> {
        *self.request.lock().unwrap() = Some(request.clone());
        atomic_write_new(&request.output_path, b"verified fake MP4")?;
        Ok(HlaeTakeMp4EncodeEvidence {
            summary: NativeMp4VideoSummary {
                output_path: request.output_path.clone(),
                output_bytes: 17,
                frame_count: 1,
                video_duration_100ns: 10_000_000,
                audio_stream_included: false,
            },
            inspection: NativeMp4VideoInspection {
                video_subtype_is_h264: true,
                audio_stream_is_aac: false,
                width: request.width,
                height: request.height,
                frame_rate: RationalFrameRate {
                    numerator: request.fps,
                    denominator: 1,
                },
                sample_count: 1,
                audio_sample_count: 0,
                first_presentation_time_100ns: 0,
                last_presentation_time_100ns: 0,
                video_duration_100ns: 10_000_000,
                audio_duration_100ns: 0,
                timestamps_are_monotonic: true,
                audio_timestamps_are_monotonic: true,
            },
        })
    }
}

#[derive(Debug)]
pub(super) struct CancellationIgnoringEncoder {
    pub(super) started: Arc<AtomicBool>,
    pub(super) release: Mutex<std::sync::mpsc::Receiver<()>>,
    pub(super) finished: Arc<tokio::sync::Notify>,
}

impl HlaeSessionEncoder for CancellationIgnoringEncoder {
    fn encode(
        &self,
        request: &HlaeTakeMp4EncodeRequest,
        _cancellation: &ProcessCancellation,
    ) -> Result<HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeError> {
        self.started.store(true, Ordering::Release);
        self.release
            .lock()
            .unwrap()
            .recv()
            .expect("release fake encoder");
        let write = atomic_write_new(&request.output_path, b"late fake MP4");
        self.finished.notify_one();
        write?;
        Ok(HlaeTakeMp4EncodeEvidence {
            summary: NativeMp4VideoSummary {
                output_path: request.output_path.clone(),
                output_bytes: 13,
                frame_count: 1,
                video_duration_100ns: 10_000_000,
                audio_stream_included: false,
            },
            inspection: NativeMp4VideoInspection {
                video_subtype_is_h264: true,
                audio_stream_is_aac: false,
                width: request.width,
                height: request.height,
                frame_rate: RationalFrameRate {
                    numerator: request.fps,
                    denominator: 1,
                },
                sample_count: 1,
                audio_sample_count: 0,
                first_presentation_time_100ns: 0,
                last_presentation_time_100ns: 0,
                video_duration_100ns: 10_000_000,
                audio_duration_100ns: 0,
                timestamps_are_monotonic: true,
                audio_timestamps_are_monotonic: true,
            },
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct FakeDiskPreflight;

impl HlaeSessionDiskPreflight for FakeDiskPreflight {
    fn preflight(
        &self,
        _staging_directory: &Path,
        staging_bytes: u64,
    ) -> Result<HlaeDiskSpaceEvidence, HlaeDiskSpacePreflightError> {
        Ok(HlaeDiskSpaceEvidence {
            available_bytes: staging_bytes + 2_000_000_000,
            required_bytes: staging_bytes + 1_000_000_000,
            staging_bytes,
            safety_reserve_bytes: 1_000_000_000,
        })
    }
}
