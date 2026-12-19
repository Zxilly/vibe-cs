use std::{collections::HashMap, sync::Arc};

use axum::http::StatusCode;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::ApiError;

/// Keyed by path *and* size, so a file replaced in place is probed again
/// rather than serving the previous file's resolution.
pub(crate) type OutputMediaCache =
    Arc<Mutex<HashMap<(String, Option<u64>), Option<crate::routes::outputs::OutputMediaInfo>>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExclusiveSession {
    Idle,
    Playback { token: Uuid },
    Recording { job_id: Uuid },
}

pub(super) fn runtime_session_busy(message: &'static str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "runtime_session_busy", message)
}
