use std::path::Path;

use axum::{Json, extract::State};
use chrono::Utc;
use serde::Serialize;
use ts_rs::TS;
use vibe_cs_domain::{AppConfig, DependencyStatus, HlaeStatus, SetupStatus};
use vibe_cs_integrations::discover_paths;

use crate::{ApiError, ApiResult, AppState};

use super::current_hlae_status;

#[derive(Debug, Serialize, TS)]
#[allow(
    clippy::struct_field_names,
    reason = "the stable wire contract names each independently detected value with a _path suffix"
)]
#[ts(export)]
pub(super) struct DetectedPathsResponse {
    cs2_path: Option<String>,
    steam_path: Option<String>,
}

pub(super) async fn detect_paths(
    State(state): State<AppState>,
) -> ApiResult<Json<DetectedPathsResponse>> {
    let config = state.storage.get_config().await?.unwrap_or_default();
    let discovery_config = config.clone();
    let paths = tokio::task::spawn_blocking(move || discover_paths(&discovery_config))
        .await
        .map_err(|error| {
            crate::ApiError::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "path_discovery_failed",
                format!("dependency discovery task failed: {error}"),
            )
        })?;
    Ok(Json(DetectedPathsResponse {
        cs2_path: lossy_path(paths.cs2.as_deref()),
        steam_path: lossy_path(paths.steam.as_deref()),
    }))
}

fn lossy_path(path: Option<&Path>) -> Option<String> {
    path.map(|path| dunce::simplified(path).to_string_lossy().into_owned())
}

pub(super) async fn setup_status(State(state): State<AppState>) -> ApiResult<Json<SetupStatus>> {
    let config = state.storage.get_config().await?.unwrap_or_default();
    let discovery_config = config.clone();
    let paths = tokio::task::spawn_blocking(move || discover_paths(&discovery_config))
        .await
        .map_err(|error| {
            ApiError::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "path_discovery_failed",
                format!("dependency discovery task failed: {error}"),
            )
        })?;
    let dependencies = dependency_statuses(&config, &paths);
    let ready = dependencies
        .iter()
        .filter(|dependency| dependency.name != "llm")
        .all(|dependency| dependency.available);
    Ok(Json(SetupStatus {
        ready,
        dependencies,
    }))
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct QuickCheckResponse {
    checks: Vec<DependencyCheck>,
    checked_at: chrono::DateTime<Utc>,
}

/// Which dependency a check is about.
///
/// Writing it down is what showed the check was incomplete. This route is the
/// environment self-check behind `/guide`, and that page has a sentence for the
/// game, for HLAE and for the encoder — but the route only ever answered about
/// the game, so two of those three could not appear and the one that did fell
/// through to a generic line. The client's `&'static str` union could not
/// notice; an enum does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum DependencyKind {
    Game,
    Hlae,
    Encoder,
}

/// Whether the dependency was found.
///
/// Two states, not four: this check is a filesystem probe, so it either found
/// the path or it did not. There is no partial result to call a warning, and
/// "checking" is the client's own loading state — its query knows it is in
/// flight without the server saying so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum DependencyState {
    Ready,
    Missing,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct DependencyCheck {
    pub(super) kind: DependencyKind,
    pub(super) state: DependencyState,
    /// The product's own name, for display. Free text, not a discriminator.
    pub(super) label: &'static str,
    pub(super) detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(super) action_path: Option<&'static str>,
}

pub(super) async fn quick_check(
    State(state): State<AppState>,
) -> ApiResult<Json<QuickCheckResponse>> {
    let config = state.storage.get_config().await?.unwrap_or_default();
    let discovery_config = config.clone();
    let paths = tokio::task::spawn_blocking(move || discover_paths(&discovery_config))
        .await
        .map_err(|error| {
            ApiError::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "path_discovery_failed",
                format!("dependency discovery task failed: {error}"),
            )
        })?;
    let hlae = current_hlae_status(&state).await?;
    let encoders = state.exports.encoders().await;
    let checks = build_quick_checks(&paths, &hlae, &encoders);
    Ok(Json(QuickCheckResponse {
        checks,
        checked_at: Utc::now(),
    }))
}

pub(super) fn build_quick_checks(
    paths: &vibe_cs_integrations::DiscoveredPaths,
    hlae: &HlaeStatus,
    encoders: &[String],
) -> Vec<DependencyCheck> {
    vec![
        check_discovered_path(
            DependencyKind::Game,
            "Counter-Strike 2",
            paths.cs2.as_deref(),
            Some("/settings"),
        ),
        DependencyCheck {
            kind: DependencyKind::Hlae,
            state: if hlae.available {
                DependencyState::Ready
            } else {
                DependencyState::Missing
            },
            label: "HLAE",
            // `messages` is the status's own account of what is wrong, and it is
            // more specific than anything reconstructed from a boolean.
            detail: hlae.executable.clone().unwrap_or_else(|| {
                hlae.messages
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "HLAE was not found".to_owned())
            }),
            action_path: Some("/settings"),
        },
        DependencyCheck {
            kind: DependencyKind::Encoder,
            state: if encoders.is_empty() {
                DependencyState::Missing
            } else {
                DependencyState::Ready
            },
            label: "Video encoder",
            detail: if encoders.is_empty() {
                "this build has no usable video encoder".to_owned()
            } else {
                encoders.join(", ")
            },
            // No settings row picks an encoder — the export request does, and it
            // is chosen per export. A path here would lead nowhere.
            action_path: None,
        },
    ]
}

fn check_discovered_path(
    kind: DependencyKind,
    label: &'static str,
    path: Option<&Path>,
    action_path: Option<&'static str>,
) -> DependencyCheck {
    DependencyCheck {
        kind,
        state: if path.is_some() {
            DependencyState::Ready
        } else {
            DependencyState::Missing
        },
        label,
        detail: path.map_or_else(
            || format!("{label} was not found"),
            |path| dunce::simplified(path).to_string_lossy().into_owned(),
        ),
        action_path,
    }
}

fn dependency_statuses(
    config: &AppConfig,
    paths: &vibe_cs_integrations::DiscoveredPaths,
) -> Vec<DependencyStatus> {
    vec![
        dependency("game", paths.cs2.as_deref()),
        DependencyStatus {
            name: "llm".to_owned(),
            available: !config.llm.provider.is_empty()
                && !config.llm.model.is_empty()
                && !config.llm.api_key.is_empty(),
            version: None,
            path: None,
            message: Some("Credentials are never included in status responses".to_owned()),
        },
    ]
}

fn dependency(name: &str, path: Option<&Path>) -> DependencyStatus {
    let available = path.is_some_and(Path::is_file);
    DependencyStatus {
        name: name.to_owned(),
        available,
        version: None,
        path: path.map(|path| dunce::simplified(path).to_string_lossy().into_owned()),
        message: (!available).then(|| format!("{name} executable was not found")),
    }
}
