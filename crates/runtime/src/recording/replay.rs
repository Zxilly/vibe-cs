use std::{collections::HashMap, sync::Arc};

use uuid::Uuid;
use vibe_cs_domain::{AnalysisRunStatus, DemoRecord, DomainError, ReplayFrame};
use vibe_cs_storage::Storage;

use super::storage_error;

pub(crate) async fn camera_run_id(
    storage: &Storage,
    demo: &DemoRecord,
) -> Result<Uuid, DomainError> {
    let run = storage
        .list_analysis_runs(demo.id)
        .await
        .map_err(|error| storage_error(&error))?
        .into_iter()
        .filter(|run| run.status == AnalysisRunStatus::Completed)
        .max_by_key(|run| run.created_at)
        .ok_or_else(|| {
            DomainError::DependencyUnavailable(
                "camera movement requires a completed analysis run".to_owned(),
            )
        })?;
    Ok(run.id)
}

pub(crate) async fn camera_replay_source(
    storage: &Storage,
    analysis_port: &dyn vibe_cs_application::AnalysisPort,
    demo: &DemoRecord,
    cache: &mut HashMap<Uuid, Arc<vibe_cs_application::ReplayPayload>>,
) -> Result<(Uuid, Arc<vibe_cs_application::ReplayPayload>), DomainError> {
    let run_id = camera_run_id(storage, demo).await?;
    let replay = if let Some(replay) = cache.get(&run_id) {
        Arc::clone(replay)
    } else {
        let replay = analysis_port.replay_from_run(run_id).await?;
        cache.insert(run_id, Arc::clone(&replay));
        replay
    };
    Ok((run_id, replay))
}

/// Retain the capture's observed frames and one bracket on each side. Planning
/// and diagnostics see the same dense poses as the frontend without cloning a
/// whole match into every prepared recording item.
pub(crate) fn capture_replay_frames(
    frames: &[ReplayFrame],
    start_tick: u64,
    end_tick: u64,
) -> Vec<ReplayFrame> {
    let start = frames
        .partition_point(|frame| frame.tick < start_tick)
        .saturating_sub(1);
    let end = (frames.partition_point(|frame| frame.tick <= end_tick) + 1).min(frames.len());
    frames[start..end].to_vec()
}
