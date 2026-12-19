use std::{io::ErrorKind, path::Path};

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use ts_rs::TS;
use uuid::Uuid;

use crate::{ApiError, ApiResult, AppState};

pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/api/app/diagnostics/export", post(export_diagnostics))
}

/// Where the diagnostic report was written.
///
/// `contains_secrets` is always false and is sent anyway: the report is a file
/// the user is about to hand to someone else, and a flag that says so on the
/// wire is what lets the page promise it without the page deciding it.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct DiagnosticExport {
    path: String,
    created_at: DateTime<Utc>,
    contains_secrets: bool,
}

async fn export_diagnostics(State(state): State<AppState>) -> ApiResult<Json<DiagnosticExport>> {
    let created_at = Utc::now();
    let config = state.storage.get_config().await?.unwrap_or_default();
    let root = state.data_dir().join("diagnostics");
    tokio::fs::create_dir_all(&root).await?;
    let document = json!({
        "created_at": created_at,
        "application": {
            "version": env!("CARGO_PKG_VERSION"),
            "started_at": state.started_at,
            "runtime_session": state.runtime_session_snapshot().await.0,
            "target_os": std::env::consts::OS,
            "target_arch": std::env::consts::ARCH,
        },
        "configuration": {
            "locale": config.locale,
            "theme": config.theme,
            "data_directory_configured": !config.data_dir.is_empty(),
            "game_path_configured": !config.cs2_path.is_empty(),
            "steam_identity_configured": !config.steam.steam_id.is_empty(),
            "steam_credentials_configured": !config.steam.web_api_key.is_empty(),
            "assistant_configured": !config.llm.provider.is_empty(),
            "assistant_key_configured": !config.llm.api_key.is_empty(),
        },
        "storage": {
            "data_directory": display_path(state.data_dir()),
            "schema_contract": "the database must match the current application schema exactly",
            "replay_cache": "entries use the current parser and replay artifact contract",
        },
        "privacy": "Credential values, access tokens, and user media contents are intentionally omitted."
    });
    let bytes = serde_json::to_vec_pretty(&document).map_err(|error| {
        tracing::error!(%error, "diagnostic document serialization failed");
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "diagnostic_export_failed",
            "The diagnostic report could not be created",
        )
    })?;
    let final_path = publish_diagnostic(&root, created_at, Uuid::new_v4(), &bytes).await?;
    Ok(Json(DiagnosticExport {
        path: display_path(&final_path),
        created_at,
        contains_secrets: false,
    }))
}

async fn publish_diagnostic(
    root: &Path,
    created_at: DateTime<Utc>,
    identifier: Uuid,
    bytes: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    let final_path = root.join(format!(
        "diagnostics-{}-{identifier}.json",
        created_at.format("%Y%m%dT%H%M%S%.9fZ")
    ));
    let temporary = root.join(format!(".{identifier}-{}.tmp", Uuid::new_v4()));
    let write_result = async {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .await?;
        file.write_all(bytes).await?;
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        tokio::fs::hard_link(&temporary, &final_path).await
    }
    .await;
    if let Err(error) = write_result {
        cleanup_diagnostic_temporary(&temporary).await;
        return Err(error);
    }
    cleanup_diagnostic_temporary(&temporary).await;
    Ok(final_path)
}

async fn cleanup_diagnostic_temporary(temporary: &Path) {
    if let Err(error) = tokio::fs::remove_file(temporary).await
        && error.kind() != ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %temporary.display(), "diagnostic temporary file cleanup failed");
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests;
