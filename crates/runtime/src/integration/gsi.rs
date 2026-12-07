use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use url::Url;
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_integrations::discover_paths;

use super::{
    RuntimeIntegrationPort, io_error, json_error,
    responses::{RecoveryStatus, typed_response},
};

const MAXIMUM_GSI_CONFIG_BYTES: usize = 64 * 1024;
pub(super) const MAXIMUM_GSI_PAYLOAD_BYTES: usize = 512 * 1024;
const MAXIMUM_RECOVERY_MARKER_BYTES: u64 = 128 * 1024;
pub(super) const GSI_FILE_NAME: &str = "gamestate_integration_vibe_cs.cfg";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct RecoveryMarker {
    recovery_required: bool,
    target: String,
    had_previous: bool,
    installed_at: DateTime<Utc>,
}

impl RuntimeIntegrationPort {
    pub(super) async fn gsi_status(&self, config: &AppConfig) -> Result<Value, DomainError> {
        let state = self.gsi.read().await.clone();
        let installed = gsi_config_path(config).is_some_and(|path| path.is_file());
        Ok(json!({
            "installed": installed,
            "fresh": state.is_fresh(Utc::now(), chrono::Duration::seconds(15)),
            "state": state,
        }))
    }

    pub(super) async fn install_gsi(
        &self,
        config: &AppConfig,
        request: &Value,
    ) -> Result<Value, DomainError> {
        if read_marker(&self.data_dir)
            .await?
            .is_some_and(|marker| marker.recovery_required)
        {
            return Err(DomainError::Conflict(
                "restore the pending managed configuration before installing again".to_owned(),
            ));
        }
        let uri = request
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| DomainError::InvalidInput("uri is required".to_owned()))?;
        validate_loopback_uri(uri)?;
        let token = request
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if token.len() > 256 || token.contains(['\r', '\n', '"']) {
            return Err(DomainError::InvalidInput(
                "GSI token contains unsupported characters".to_owned(),
            ));
        }
        let target = gsi_config_path(config).ok_or_else(|| {
            DomainError::DependencyUnavailable("CS2 installation was not found".to_owned())
        })?;
        let overwrite = request
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if target.exists() && !overwrite {
            return Err(DomainError::Conflict(
                "GSI configuration already exists; explicit overwrite is required".to_owned(),
            ));
        }

        let recovery_dir = self.data_dir.join("recovery");
        tokio::fs::create_dir_all(&recovery_dir)
            .await
            .map_err(|error| io_error("create recovery directory", &error))?;
        let backup = recovery_dir.join("gsi-config.backup");
        let had_previous = target.is_file();
        if had_previous {
            let metadata = tokio::fs::metadata(&target)
                .await
                .map_err(|error| io_error("inspect existing GSI configuration", &error))?;
            if metadata.len() > MAXIMUM_GSI_CONFIG_BYTES as u64 {
                return Err(DomainError::InvalidInput(
                    "existing GSI configuration is too large to back up safely".to_owned(),
                ));
            }
            tokio::fs::copy(&target, &backup)
                .await
                .map_err(|error| io_error("back up GSI configuration", &error))?;
        } else if backup.exists() {
            tokio::fs::remove_file(&backup)
                .await
                .map_err(|error| io_error("remove stale GSI backup", &error))?;
        }

        let escaped_uri = uri.replace('\\', "\\\\").replace('"', "\\\"");
        let escaped_token = token.replace('\\', "\\\\");
        let contents = format!(
            "\"Vibe CS\"\n{{\n  \"uri\" \"{escaped_uri}\"\n  \"timeout\" \"5.0\"\n  \"buffer\" \"0.1\"\n  \"throttle\" \"0.1\"\n  \"heartbeat\" \"15.0\"\n  \"auth\" {{ \"token\" \"{escaped_token}\" }}\n  \"data\" {{ \"provider\" \"1\" \"map\" \"1\" \"player_id\" \"1\" \"player_state\" \"1\" \"player_match_stats\" \"1\" \"round\" \"1\" \"bomb\" \"1\" }}\n}}\n"
        );
        if contents.len() > MAXIMUM_GSI_CONFIG_BYTES {
            return Err(DomainError::InvalidInput(
                "generated GSI configuration is too large".to_owned(),
            ));
        }
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| io_error("create CS2 configuration directory", &error))?;
        }
        let marker = RecoveryMarker {
            recovery_required: true,
            target: target.to_string_lossy().into_owned(),
            had_previous,
            installed_at: Utc::now(),
        };
        write_marker(&self.data_dir, &marker).await?;
        write_atomic(&target, contents.as_bytes()).await?;
        Ok(json!({
            "installed": true,
            "path": target,
            "recovery_required": true,
        }))
    }

    pub(super) async fn restore_gsi(&self, config: &AppConfig) -> Result<Value, DomainError> {
        let marker = read_marker(&self.data_dir).await?.ok_or_else(|| {
            DomainError::Conflict("no managed configuration recovery is pending".to_owned())
        })?;
        if !marker.recovery_required {
            return Err(DomainError::Conflict(
                "no managed configuration recovery is pending".to_owned(),
            ));
        }
        let target = gsi_config_path(config).ok_or_else(|| {
            DomainError::DependencyUnavailable("CS2 installation was not found".to_owned())
        })?;
        if marker.target != target.to_string_lossy() {
            return Err(DomainError::Conflict(
                "recovery marker does not match the configured CS2 installation".to_owned(),
            ));
        }
        let backup = self.data_dir.join("recovery/gsi-config.backup");
        if marker.had_previous {
            let bytes = tokio::fs::read(&backup)
                .await
                .map_err(|error| io_error("read GSI backup", &error))?;
            if bytes.len() > MAXIMUM_GSI_CONFIG_BYTES {
                return Err(DomainError::InvalidInput(
                    "GSI backup is too large to restore safely".to_owned(),
                ));
            }
            write_atomic(&target, &bytes).await?;
            tokio::fs::remove_file(&backup)
                .await
                .map_err(|error| io_error("remove restored GSI backup", &error))?;
        } else if target.exists() {
            tokio::fs::remove_file(&target)
                .await
                .map_err(|error| io_error("remove managed GSI configuration", &error))?;
        }
        let marker_path = marker_path(&self.data_dir);
        tokio::fs::remove_file(marker_path)
            .await
            .map_err(|error| io_error("remove recovery marker", &error))?;
        Ok(json!({ "restored": true, "recovery_required": false }))
    }

    pub(super) async fn recovery_status(&self) -> Result<Value, DomainError> {
        let marker = read_marker(&self.data_dir).await?;
        // The marker is this port's own on-disk record — `target`, `had_previous`,
        // `installed_at` — and it used to be serialised straight out to a client
        // that reads `reason`, `backup_created_at` and `affected_files`. None of
        // those three were ever sent, so the recovery page rendered a hard-coded
        // fallback for the reason and read `.length` off an absent array. Same
        // information, translated into what the route promises.
        typed_response(marker.map_or_else(
            || RecoveryStatus {
                recovery_required: false,
                reason: None,
                backup_created_at: None,
                affected_files: Vec::new(),
            },
            |marker| {
                RecoveryStatus {
                    recovery_required: marker.recovery_required,
                    reason: Some(
                        if marker.had_previous {
                            "managed GSI configuration replaced an existing file"
                        } else {
                            "managed GSI configuration is still installed"
                        }
                        .to_owned(),
                    ),
                    backup_created_at: Some(marker.installed_at),
                    affected_files: vec![marker.target],
                }
            },
        ))
    }
}

fn gsi_config_path(config: &AppConfig) -> Option<PathBuf> {
    let executable = discover_paths(config).cs2?;
    gsi_config_path_from_executable(&executable)
}

pub(super) fn gsi_config_path_from_executable(executable: &Path) -> Option<PathBuf> {
    executable
        .ancestors()
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("game"))
        })
        .map(|game| game.join("csgo/cfg").join(GSI_FILE_NAME))
}

pub(super) fn validate_loopback_uri(value: &str) -> Result<(), DomainError> {
    if value.len() > 2_048 || value.contains(['\0', '\r', '\n', '"']) {
        return Err(DomainError::InvalidInput(
            "GSI URI contains unsupported characters".to_owned(),
        ));
    }
    let uri = Url::parse(value)
        .map_err(|error| DomainError::InvalidInput(format!("invalid GSI URI: {error}")))?;
    if uri.scheme() != "http"
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.host_str().is_none_or(|host| {
            !matches!(
                host.to_ascii_lowercase().as_str(),
                "localhost" | "127.0.0.1" | "::1"
            )
        })
    {
        return Err(DomainError::InvalidInput(
            "GSI URI must be an unauthenticated loopback HTTP URL".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn marker_path(data_dir: &Path) -> PathBuf {
    data_dir.join("recovery/config-backup.json")
}

async fn read_marker(data_dir: &Path) -> Result<Option<RecoveryMarker>, DomainError> {
    let path = marker_path(data_dir);
    let metadata = match tokio::fs::metadata(&path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("inspect recovery marker", &error)),
    };
    if !metadata.is_file() || metadata.len() > MAXIMUM_RECOVERY_MARKER_BYTES {
        return Err(DomainError::InvalidInput(
            "configuration recovery marker is invalid or too large".to_owned(),
        ));
    }
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|error| io_error("read recovery marker", &error))?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| DomainError::InvalidInput(format!("invalid recovery marker: {error}")))
}

async fn write_marker(data_dir: &Path, marker: &RecoveryMarker) -> Result<(), DomainError> {
    let bytes = serde_json::to_vec(marker).map_err(|error| json_error(&error))?;
    write_atomic(&marker_path(data_dir), &bytes).await
}

async fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), DomainError> {
    let parent = path.parent().ok_or_else(|| {
        DomainError::InvalidInput("managed file has no parent directory".to_owned())
    })?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| io_error("create managed file directory", &error))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("managed-file");
    let temporary = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
    let write_result = async {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .await
            .map_err(|error| io_error("create temporary managed file", &error))?;
        file.write_all(bytes)
            .await
            .map_err(|error| io_error("write temporary managed file", &error))?;
        file.flush()
            .await
            .map_err(|error| io_error("flush temporary managed file", &error))?;
        file.sync_all()
            .await
            .map_err(|error| io_error("sync temporary managed file", &error))?;
        Ok::<_, DomainError>(())
    }
    .await;
    if let Err(error) = write_result {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(error);
    }
    let publication = publish_temporary(&temporary, path).await;
    if publication.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    publication
}

#[cfg(not(windows))]
async fn publish_temporary(temporary: &Path, target: &Path) -> Result<(), DomainError> {
    tokio::fs::rename(temporary, target)
        .await
        .map_err(|error| io_error("publish managed file", &error))
}

#[cfg(windows)]
async fn publish_temporary(temporary: &Path, target: &Path) -> Result<(), DomainError> {
    let metadata = match tokio::fs::metadata(target).await {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_error("inspect managed file target", &error)),
    };
    let Some(metadata) = metadata else {
        return tokio::fs::rename(temporary, target)
            .await
            .map_err(|error| io_error("publish managed file", &error));
    };
    if !metadata.is_file() {
        return Err(DomainError::Conflict(
            "managed file target is not a regular file".to_owned(),
        ));
    }

    let parent = target.parent().ok_or_else(|| {
        DomainError::InvalidInput("managed file has no parent directory".to_owned())
    })?;
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("managed-file");
    let displaced = parent.join(format!(".{file_name}.{}.previous", Uuid::new_v4()));
    tokio::fs::rename(target, &displaced)
        .await
        .map_err(|error| io_error("stage previous managed file", &error))?;

    match tokio::fs::rename(temporary, target).await {
        Ok(()) => {
            if let Err(error) = tokio::fs::remove_file(&displaced).await {
                tracing::warn!(
                    %error,
                    path = %displaced.display(),
                    "published managed file but could not remove displaced copy"
                );
            }
            Ok(())
        }
        Err(publication_error) => {
            if let Err(rollback_error) = tokio::fs::rename(&displaced, target).await {
                tracing::error!(
                    error = %rollback_error,
                    path = %displaced.display(),
                    "managed file publication and automatic rollback both failed; displaced copy was preserved"
                );
                return Err(DomainError::Internal(format!(
                    "publish managed file: {publication_error}; previous file remains at {}",
                    displaced.display()
                )));
            }
            Err(io_error("publish managed file", &publication_error))
        }
    }
}
