pub(crate) mod job;
#[cfg(test)]
mod tests;

use std::{path::Path, sync::Arc, time::Duration};

use crate::{FilterPlan, MediaError, MediaResult, ProcessCancellation, publish_temporary_output};

pub use self::job::{NativeInput, NativeJob};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FfmpegProgress {
    pub out_time_seconds: f64,
    pub completed: bool,
}

pub type ProgressCallback = Arc<dyn Fn(FfmpegProgress) + Send + Sync>;

/// Executes an editor/render plan in-process through libavformat, libavfilter,
/// and libavcodec. No `FFmpeg` executable or command shell is started.
///
/// # Errors
///
/// Returns an error for unsupported generated options, native pipeline
/// failures, cancellation, invalid output, or publication failure.
pub async fn execute_native_filter_plan_with_progress(
    plan: &FilterPlan,
    cancellation: &ProcessCancellation,
    progress: ProgressCallback,
) -> MediaResult<()> {
    if plan.final_output.exists() {
        return Err(MediaError::OutputExists(plan.final_output.clone()));
    }
    if plan.temporary_output.exists() {
        return Err(MediaError::OutputExists(plan.temporary_output.clone()));
    }
    let primary = plan.job.clone();
    let temporary = plan.temporary_output.clone();
    let cancellation_for_worker = cancellation.clone();
    let progress_for_worker = Arc::clone(&progress);
    let mut execution = tokio::task::spawn_blocking(move || {
        run_native_job(
            primary,
            &temporary,
            &cancellation_for_worker,
            &progress_for_worker,
        )
    })
    .await
    .map_err(|error| MediaError::NativeFfmpeg(format!("native render task failed: {error}")))?;

    if execution.is_err()
        && !cancellation.is_cancelled()
        && let Some(fallback) = plan.fallback_job.clone()
    {
        let _ = std::fs::remove_file(&plan.temporary_output);
        progress(FfmpegProgress::default());
        let temporary = plan.temporary_output.clone();
        let cancellation_for_worker = cancellation.clone();
        let progress_for_worker = Arc::clone(&progress);
        execution = tokio::task::spawn_blocking(move || {
            run_native_job(
                fallback,
                &temporary,
                &cancellation_for_worker,
                &progress_for_worker,
            )
        })
        .await
        .map_err(|error| MediaError::NativeFfmpeg(format!("native render task failed: {error}")))?;
    }
    if let Err(error) = execution {
        let _ = std::fs::remove_file(&plan.temporary_output);
        return Err(error);
    }
    if cancellation.is_cancelled() {
        let _ = std::fs::remove_file(&plan.temporary_output);
        return Err(MediaError::Cancelled);
    }
    let publication = publish_temporary_output(&plan.temporary_output, &plan.final_output);
    if publication.is_err() {
        let _ = std::fs::remove_file(&plan.temporary_output);
    }
    publication
}

/// Executes an in-process editor/render plan without observing progress.
///
/// # Errors
///
/// Returns the same failures as [`execute_native_filter_plan_with_progress`].
pub async fn execute_native_filter_plan(
    plan: &FilterPlan,
    cancellation: &ProcessCancellation,
) -> MediaResult<()> {
    execute_native_filter_plan_with_progress(plan, cancellation, Arc::new(|_| {})).await
}

fn run_native_job(
    job: NativeJob,
    output: &Path,
    cancellation: &ProcessCancellation,
    callback: &ProgressCallback,
) -> MediaResult<()> {
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let context = job.into_context(output)?;
    let scheduler = context
        .start()
        .map_err(|error| MediaError::NativeFfmpeg(error.to_string()))?;
    let progress = scheduler.progress_handle();
    while !progress.is_ended() {
        if cancellation.is_cancelled() {
            scheduler.abort();
            return Err(MediaError::Cancelled);
        }
        let snapshot = progress.snapshot();
        let out_time_seconds = snapshot
            .outputs()
            .first()
            .and_then(ez_ffmpeg::core::scheduler::progress::OutputProgress::out_time_us)
            .map_or(0.0, progress_seconds);
        callback(FfmpegProgress {
            out_time_seconds,
            completed: false,
        });
        std::thread::sleep(Duration::from_millis(100));
    }
    scheduler
        .wait()
        .map_err(|error| MediaError::NativeFfmpeg(error.to_string()))?;
    callback(FfmpegProgress {
        out_time_seconds: progress
            .snapshot()
            .outputs()
            .first()
            .and_then(ez_ffmpeg::core::scheduler::progress::OutputProgress::out_time_us)
            .map_or(0.0, progress_seconds),
        completed: true,
    });
    Ok(())
}

fn progress_seconds(microseconds: i64) -> f64 {
    u64::try_from(microseconds)
        .map(Duration::from_micros)
        .map_or(0.0, |duration| duration.as_secs_f64())
}
