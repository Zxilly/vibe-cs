use std::{io::Write, path::Path};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangedEvent {
    pub resource: String,
    pub action: String,
    pub id: Option<Uuid>,
    pub changed_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct EventHub {
    sender: broadcast::Sender<ChangedEvent>,
}

impl Default for EventHub {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(256);
        Self { sender }
    }
}

impl EventHub {
    pub fn subscribe(&self) -> broadcast::Receiver<ChangedEvent> {
        self.sender.subscribe()
    }

    pub fn publish(&self, resource: &str, action: &str, id: Option<Uuid>) {
        let _ = self.sender.send(ChangedEvent {
            resource: resource.to_owned(),
            action: action.to_owned(),
            id,
            changed_at: Utc::now(),
        });
    }
}

const GSI_TOKEN_FILE_NAME: &str = ".gsi-auth-token";

pub(super) fn load_or_create_gsi_token(data_dir: &Path) -> String {
    let path = data_dir.join(GSI_TOKEN_FILE_NAME);
    if let Some(token) = read_gsi_token(&path) {
        return token;
    }
    if let Err(error) = std::fs::create_dir_all(data_dir) {
        tracing::error!(%error, path = %data_dir.display(), "unable to create GSI token directory");
        return Uuid::new_v4().to_string();
    }
    let token = Uuid::new_v4().to_string();
    let temporary = data_dir.join(format!("{GSI_TOKEN_FILE_NAME}.{}.tmp", Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    match options.open(&temporary) {
        Ok(mut file) => {
            let persisted = file
                .write_all(token.as_bytes())
                .and_then(|()| file.flush())
                .and_then(|()| file.sync_all());
            if let Err(error) = persisted {
                tracing::error!(%error, path = %temporary.display(), "unable to persist GSI token");
                drop(file);
                let _ = std::fs::remove_file(&temporary);
                return token;
            }
            drop(file);
            let publication = std::fs::hard_link(&temporary, &path);
            let _ = std::fs::remove_file(&temporary);
            match publication {
                Ok(()) => token,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read_gsi_token(
                    &path,
                )
                .unwrap_or_else(|| {
                    tracing::error!(path = %path.display(), "existing GSI token file is invalid");
                    token
                }),
                Err(error) => {
                    tracing::error!(%error, path = %path.display(), "unable to publish GSI token file");
                    token
                }
            }
        }
        Err(error) => {
            tracing::error!(%error, path = %temporary.display(), "unable to create temporary GSI token file");
            token
        }
    }
}

fn read_gsi_token(path: &Path) -> Option<String> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > 128 {
        return None;
    }
    let token = std::fs::read_to_string(path).ok()?;
    Uuid::parse_str(token.trim())
        .ok()
        .map(|token| token.to_string())
}
