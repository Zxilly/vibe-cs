use std::{collections::HashMap, sync::Arc};

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde_json::json;
use tokio::sync::{Mutex, watch};
use tokio::time::Instant;
use uuid::Uuid;

use crate::{ApiError, IntegrationPort};

/// Keyed by path *and* size, so a file replaced in place is probed again
/// rather than serving the previous file's resolution.
pub(crate) type OutputMediaCache =
    Arc<Mutex<HashMap<(String, Option<u64>), Option<crate::routes::outputs::OutputMediaInfo>>>>;

#[derive(Debug, Clone)]
pub(crate) struct RecordingPlanLease {
    pub(crate) items: Vec<vibe_cs_domain::RecordingRequest>,
    pub(crate) retry_of: Option<Uuid>,
    pub(crate) project_source: Option<crate::routes::recording::ProjectRecordingSource>,
    pub(crate) binding_sha256: String,
    pub(crate) expires_at: DateTime<Utc>,
    pub(crate) deadline: Instant,
    pub(crate) state: RecordingPlanLeaseState,
    pub(crate) transitions: watch::Sender<RecordingPlanLeaseState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordingPlanLeaseState {
    Ready,
    Starting { job_id: Uuid },
    Started { job_id: Uuid },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuntimeSessionState {
    Idle,
    PlaybackLaunching { token: Uuid },
    PlaybackActive { token: Uuid },
    PlaybackStopping { token: Uuid },
    Recording { job_id: Uuid },
}

pub(crate) struct PlaybackSessionReservation {
    pub(super) sessions: Arc<Mutex<RuntimeSessionState>>,
    pub(super) cleanup: Arc<dyn IntegrationPort>,
    pub(super) token: Uuid,
    pub(super) runtime_launch_started: bool,
    pub(super) armed: bool,
}

impl PlaybackSessionReservation {
    pub(crate) const fn token(&self) -> Uuid {
        self.token
    }

    pub(crate) const fn begin_runtime_launch(&mut self) {
        self.runtime_launch_started = true;
    }

    pub(crate) async fn mark_active(mut self) -> bool {
        let activated = {
            let mut session = self.sessions.lock().await;
            if matches!(*session, RuntimeSessionState::PlaybackLaunching { token } if token == self.token)
            {
                *session = RuntimeSessionState::PlaybackActive { token: self.token };
                true
            } else {
                false
            }
        };
        if activated {
            self.armed = false;
        }
        activated
    }
}

impl Drop for PlaybackSessionReservation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let sessions = Arc::clone(&self.sessions);
        let token = self.token;
        if !self.runtime_launch_started {
            let _release_task = tokio::spawn(async move {
                release_playback_session(&sessions, token).await;
            });
            return;
        }
        let cleanup = Arc::clone(&self.cleanup);
        let _cleanup_task = tokio::spawn(async move {
            {
                let mut session = sessions.lock().await;
                if !matches!(
                    *session,
                    RuntimeSessionState::PlaybackLaunching { token: active }
                        | RuntimeSessionState::PlaybackActive { token: active }
                        if active == token
                ) {
                    return;
                }
                *session = RuntimeSessionState::PlaybackStopping { token };
            }
            reconcile_playback_stop(&sessions, &cleanup, token).await;
        });
    }
}

async fn release_playback_session(sessions: &Mutex<RuntimeSessionState>, token: Uuid) {
    let mut session = sessions.lock().await;
    if matches!(
        *session,
        RuntimeSessionState::PlaybackLaunching { token: active }
            | RuntimeSessionState::PlaybackActive { token: active }
            | RuntimeSessionState::PlaybackStopping { token: active }
            if active == token
    ) {
        *session = RuntimeSessionState::Idle;
    }
}

pub(crate) struct PlaybackStopReservation {
    pub(super) sessions: Arc<Mutex<RuntimeSessionState>>,
    pub(super) cleanup: Arc<dyn IntegrationPort>,
    pub(super) token: Uuid,
    pub(super) armed: bool,
}

impl PlaybackStopReservation {
    pub(crate) const fn token(&self) -> Uuid {
        self.token
    }

    pub(crate) async fn complete(mut self) {
        release_playback_session(&self.sessions, self.token).await;
        self.armed = false;
    }
}

impl Drop for PlaybackStopReservation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let sessions = Arc::clone(&self.sessions);
        let cleanup = Arc::clone(&self.cleanup);
        let token = self.token;
        let _reconcile_task = tokio::spawn(async move {
            reconcile_playback_stop(&sessions, &cleanup, token).await;
        });
    }
}

async fn reconcile_playback_stop(
    sessions: &Mutex<RuntimeSessionState>,
    cleanup: &Arc<dyn IntegrationPort>,
    token: Uuid,
) {
    let stopped = cleanup
        .request("demo_stop", json!({ "session_token": token }))
        .await
        .ok()
        .and_then(|response| response.get("stopped").and_then(serde_json::Value::as_bool))
        .unwrap_or(false);
    let mut session = sessions.lock().await;
    if !matches!(*session, RuntimeSessionState::PlaybackStopping { token: active } if active == token)
    {
        return;
    }
    *session = if stopped {
        RuntimeSessionState::Idle
    } else {
        RuntimeSessionState::PlaybackActive { token }
    };
}

pub(super) fn runtime_session_busy(message: &'static str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "runtime_session_busy", message)
}
