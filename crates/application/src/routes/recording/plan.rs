use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use tokio::time::Duration;
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    DirectorPlan, DirectorShotKind, HlaeCameraStyle, MatchAnalysis, RecordingJob, RecordingRequest,
};
use vibe_cs_recording::{DirectorPolicy, build_director_plan};

use crate::{
    ApiError, ApiResult, AppState,
    state::{RecordingPlanLease, RecordingPlanLeaseState},
};

use super::parse_id;

const RECORDING_PLAN_TTL: chrono::Duration = chrono::Duration::minutes(5);
const RECORDING_PLAN_TTL_DURATION: Duration = Duration::from_mins(5);
const MAXIMUM_RECORDING_PLAN_LEASES: usize = 32;

#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct ProjectRecordingSource {
    pub(crate) project_id: Uuid,
}

/// The single recording-plan contract. It is `pub(super)` rather than private
/// because [`create_recording_plan`] is also the entry point the Agent plan
/// route uses; both paths must answer with the same document.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub(crate) struct RecordingPlanResponse {
    plan_id: Uuid,
    expires_at: chrono::DateTime<Utc>,
    active_items: usize,
    disabled_items: usize,
    estimated_seconds: Option<f64>,
    warnings: Vec<String>,
    items: Vec<RecordingRequest>,
    director: DirectorPlan,
}

pub(super) async fn retry_plan(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<RecordingPlanResponse>> {
    let parent_id = parse_id(&id)?;
    let parent = retryable_recording_parent(&state, parent_id).await?;
    let items = parent.retryable_suffix()?.to_vec();
    let project_source = state
        .storage
        .get_project_recording_run(parent_id)
        .await?
        .map(|project_id| ProjectRecordingSource { project_id });
    create_recording_plan(&state, items, Some(parent_id), project_source).await
}

/// Turns an assembled queue into a leased, preflighted recording plan.
///
/// Every route that produces a recording plan goes through this one function -
/// `/api/recording/plan`, the retry plan, and the Agent plan route in
/// [`crate::routes::agent_sessions`]. The director orchestration, the duration
/// estimate, the plan lease and its TTL all live here, so a second caller that
/// reimplemented them would be a second, silently diverging behaviour.
pub(in crate::routes) async fn create_recording_plan(
    state: &AppState,
    active_items: Vec<RecordingRequest>,
    retry_of: Option<Uuid>,
    project_source: Option<ProjectRecordingSource>,
) -> ApiResult<Json<RecordingPlanResponse>> {
    let mut warnings = Vec::new();
    if active_items.is_empty() {
        return Err(ApiError::invalid(
            "recording queue must contain at least one executable item",
        ));
    }
    let disabled_items = 0;
    let analyses = load_analyses(state, &active_items).await?;
    let director = build_director_plan(&active_items, &analyses, DirectorPolicy::default());
    if retry_of.is_none() && director.unresolved_victim_requests > 0 {
        return Err(ApiError::invalid(
            "the director plan cannot satisfy every requested victim reaction from persisted analysis evidence",
        ));
    }
    // Agent plans already contain the user-visible shot order and identities.
    // Re-directing them here would replace each shot id with a transient queue
    // id, so the resulting Take could no longer bind back to its composition
    // slot. The director remains authoritative for the generic recording queue.
    let executable_items = if retry_of.is_some() || project_source.is_some() {
        active_items.clone()
    } else {
        executable_director_requests(&active_items, &director)
    };
    if executable_items.is_empty() {
        return Err(ApiError::invalid(
            "the director plan did not produce an executable recording shot",
        ));
    }
    let config = state.storage.get_config().await?.unwrap_or_default();
    let cached_indices = cached_item_indices(state, &executable_items, &config.recording).await?;
    let estimated_seconds =
        estimated_recording_seconds(&executable_items, &analyses, &cached_indices);
    if estimated_seconds.is_none() {
        warnings.push(
            "duration unavailable until every Demo has a persisted, valid analyzed tick rate"
                .to_owned(),
        );
    }
    let binding_before_preflight =
        recording_plan_binding(state, &executable_items, retry_of, project_source).await?;
    state.recording.preflight(&executable_items).await?;
    let binding_sha256 =
        recording_plan_binding(state, &executable_items, retry_of, project_source).await?;
    if binding_sha256 != binding_before_preflight {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "recording_plan_changed_during_preflight",
            "Recording inputs changed during preflight; create the plan again",
        ));
    }
    let plan_id = Uuid::new_v4();
    let expires_at = Utc::now() + RECORDING_PLAN_TTL;
    let deadline = tokio::time::Instant::now() + RECORDING_PLAN_TTL_DURATION;
    let (transitions, _) = tokio::sync::watch::channel(RecordingPlanLeaseState::Ready);
    // Built once and shared: the lease keeps it so a reload answers the same
    // document, and the caller gets a clone of that same value rather than a
    // second one assembled from the same inputs.
    let response = RecordingPlanResponse {
        plan_id,
        expires_at,
        active_items: active_items.len(),
        disabled_items,
        estimated_seconds,
        warnings,
        items: executable_items.clone(),
        director,
    };
    {
        let mut leases = state.recording_plans.lock().await;
        let now = Utc::now();
        let now_deadline = tokio::time::Instant::now();
        leases.retain(|_, lease| {
            matches!(lease.state, RecordingPlanLeaseState::Starting { .. })
                || (lease.expires_at > now && lease.deadline > now_deadline)
        });
        if leases.len() >= MAXIMUM_RECORDING_PLAN_LEASES {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "recording_plan_capacity_exhausted",
                "Too many recording plans are active; retry after an existing plan expires",
            ));
        }
        leases.insert(
            plan_id,
            RecordingPlanLease {
                items: executable_items,
                retry_of,
                project_source,
                binding_sha256,
                expires_at,
                deadline,
                state: RecordingPlanLeaseState::Ready,
                transitions,
            },
        );
    }
    Ok(Json(response))
}

#[derive(Serialize)]
struct RecordingPlanDemoBinding {
    demo_id: Uuid,
    path: String,
    content_sha256: Option<String>,
    file_size: u64,
    analysis: Option<MatchAnalysis>,
}

#[derive(Serialize)]
struct RecordingPlanBinding<'a> {
    items: &'a [RecordingRequest],
    recording: &'a vibe_cs_domain::RecordingDefaults,
    cs2_path: &'a str,
    steam_path: &'a str,
    demos: Vec<RecordingPlanDemoBinding>,
    retry: Option<RecordingRetryPlanBinding>,
    project_source: Option<ProjectRecordingSource>,
}

#[derive(Serialize)]
struct RecordingRetryPlanBinding {
    parent_id: Uuid,
    parent_updated_at: chrono::DateTime<Utc>,
    eligible_suffix_sha256: String,
}

async fn retryable_recording_parent(state: &AppState, parent_id: Uuid) -> ApiResult<RecordingJob> {
    state
        .storage
        .get_retryable_recording_job(parent_id)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "recording_job_not_retryable",
                "Recording job has no unclaimed, identity-proven suffix to retry",
            )
        })
}

pub(super) async fn recording_plan_binding(
    state: &AppState,
    items: &[RecordingRequest],
    retry_of: Option<Uuid>,
    project_source: Option<ProjectRecordingSource>,
) -> ApiResult<String> {
    let config = state.storage.get_config().await?.unwrap_or_default();
    let mut demo_ids = items.iter().map(|item| item.demo_id).collect::<Vec<_>>();
    demo_ids.sort_unstable();
    demo_ids.dedup();
    let mut demos = Vec::with_capacity(demo_ids.len());
    for demo_id in demo_ids {
        let demo = state
            .storage
            .get_demo(demo_id)
            .await?
            .ok_or_else(|| ApiError::not_found("recording demo"))?;
        let analysis = state.storage.get_analysis(demo_id).await?;
        demos.push(RecordingPlanDemoBinding {
            demo_id,
            path: demo.path,
            content_sha256: demo.content_sha256,
            file_size: demo.file_size,
            analysis,
        });
    }
    let retry = if let Some(parent_id) = retry_of {
        let parent = retryable_recording_parent(state, parent_id).await?;
        let suffix = parent.retryable_suffix()?;
        if suffix != items {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "recording_retry_suffix_changed",
                "Recording retry suffix changed; create the retry plan again",
            ));
        }
        let suffix_bytes = serde_json::to_vec(suffix).map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "recording_retry_binding_failed",
                format!("Recording retry binding failed: {error}"),
            )
        })?;
        Some(RecordingRetryPlanBinding {
            parent_id,
            parent_updated_at: parent.updated_at,
            eligible_suffix_sha256: hex::encode(Sha256::digest(suffix_bytes)),
        })
    } else {
        None
    };
    let bytes = serde_json::to_vec(&RecordingPlanBinding {
        items,
        recording: &config.recording,
        cs2_path: &config.cs2_path,
        steam_path: &config.steam_path,
        demos,
        retry,
        project_source,
    })
    .map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "recording_plan_binding_failed",
            format!("Recording plan binding failed: {error}"),
        )
    })?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

async fn cached_item_indices(
    state: &AppState,
    items: &[RecordingRequest],
    defaults: &vibe_cs_domain::RecordingDefaults,
) -> ApiResult<std::collections::HashSet<usize>> {
    let mut cached = std::collections::HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let fingerprint = item.spec_fingerprint(defaults)?;
        let candidates = state
            .storage
            .find_recorded_clips_by_spec_fingerprint(fingerprint)
            .await?;
        for candidate in candidates {
            if candidate.demo_id == Some(item.demo_id)
                && candidate.duration_seconds.is_finite()
                && candidate.duration_seconds > 0.0
                && tokio::fs::metadata(&candidate.path)
                    .await
                    .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
            {
                cached.insert(index);
                break;
            }
        }
    }
    Ok(cached)
}

fn estimated_recording_seconds(
    items: &[RecordingRequest],
    analyses: &[MatchAnalysis],
    cached_indices: &std::collections::HashSet<usize>,
) -> Option<f64> {
    let tick_rates = analyses
        .iter()
        .map(|analysis| (analysis.demo_id, analysis.tick_rate))
        .collect::<std::collections::HashMap<_, _>>();
    items
        .iter()
        .enumerate()
        .try_fold(0.0, |total, (index, item)| {
            if cached_indices.contains(&index) {
                return Some(total);
            }
            let tick_rate = tick_rates.get(&item.demo_id).copied()?;
            if !tick_rate.is_finite() || !(1.0..=256.0).contains(&tick_rate) {
                return None;
            }
            let tick_span = item.end_tick.saturating_sub(item.start_tick);
            let tick_span = u32::try_from(tick_span).ok()?;
            Some(
                total
                    + f64::from(tick_span) / tick_rate
                    + item.pre_roll_seconds
                    + item.post_roll_seconds,
            )
        })
}

async fn load_analyses(
    state: &AppState,
    items: &[RecordingRequest],
) -> ApiResult<Vec<MatchAnalysis>> {
    let mut analyses = Vec::new();
    for demo_id in items
        .iter()
        .map(|item| item.demo_id)
        .collect::<std::collections::HashSet<_>>()
    {
        if let Some(analysis) = state.storage.get_analysis(demo_id).await? {
            analyses.push(analysis);
        }
    }
    Ok(analyses)
}

fn executable_director_requests(
    source: &[RecordingRequest],
    plan: &DirectorPlan,
) -> Vec<RecordingRequest> {
    plan.shots
        .iter()
        .filter_map(|shot| {
            let matching = source.iter().filter(|item| {
                item.demo_id == shot.demo_id
                    && item.start_tick <= shot.end_tick
                    && item.end_tick >= shot.start_tick
                    && (shot.kind == DirectorShotKind::VictimReaction
                        || item.player_id == shot.player_id)
            });
            let mut matching = matching.peekable();
            let first = matching.next()?;
            let mut request = first.clone();
            request.id = Some(Uuid::new_v4());
            request.player_id.clone_from(&shot.player_id);
            request.start_tick = shot.start_tick;
            request.end_tick = shot.end_tick;
            request.victim_pov = false;
            if shot.kind == DirectorShotKind::VictimReaction {
                request.player_id.clone_from(&first.player_id);
                request.victim_pov = true;
                request.camera_style = HlaeCameraStyle::Pov;
                request.title = format!("{} · 受害者反应", request.title);
                request.pre_roll_seconds = 0.0;
                request.post_roll_seconds = 0.0;
            } else if shot.source_item_ids.len() > 1 {
                request.title = format!("{} · 合并镜头", request.title);
            }
            Some(request)
        })
        .collect()
}
