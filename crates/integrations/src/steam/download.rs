use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;
use url::Url;

use super::{SteamWebClient, UnconfiguredSteamPort, usize_limit};
use crate::{IntegrationError, IntegrationResult};

#[derive(Debug, Clone)]
pub struct DemoDownloadRequest {
    pub url: Url,
    pub destination: PathBuf,
    pub maximum_bytes: u64,
}

impl DemoDownloadRequest {
    /// Validates Valve host, archive suffix, destination, and size bound.
    ///
    /// # Errors
    ///
    /// Returns an error when the request could escape the supported download boundary.
    pub fn validate(&self) -> IntegrationResult<()> {
        let host = self.url.host_str().unwrap_or_default().to_ascii_lowercase();
        if !matches!(self.url.scheme(), "http" | "https")
            || !(host == "replay.valve.net"
                || (host.starts_with("replay") && host.ends_with(".valve.net")))
            || !self.url.path().to_ascii_lowercase().ends_with(".dem.bz2")
        {
            return Err(IntegrationError::InvalidInput(
                "demo URL must be a Valve replay .dem.bz2 URL".to_owned(),
            ));
        }
        if self.url.username() != "" || self.url.password().is_some() {
            return Err(IntegrationError::InvalidInput(
                "demo URL must not embed credentials".to_owned(),
            ));
        }
        if self.maximum_bytes == 0 || self.maximum_bytes > 2 * 1024 * 1024 * 1024 {
            return Err(IntegrationError::InvalidInput(
                "invalid demo download size limit".to_owned(),
            ));
        }
        if self
            .destination
            .extension()
            .and_then(|value| value.to_str())
            .is_none_or(|value| !value.eq_ignore_ascii_case("bz2"))
        {
            return Err(IntegrationError::InvalidInput(
                "download destination must end in .bz2".to_owned(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
pub trait DemoDownloadPort: Send + Sync {
    async fn download_archive(&self, request: DemoDownloadRequest) -> IntegrationResult<PathBuf>;

    async fn download_archive_observed(
        &self,
        request: DemoDownloadRequest,
        cancellation: DownloadCancellation,
        observer: Option<Arc<dyn DemoDownloadObserver>>,
    ) -> IntegrationResult<PathBuf> {
        if cancellation.is_cancelled() {
            return Err(IntegrationError::Cancelled);
        }
        let path = self.download_archive(request).await?;
        if let Some(observer) = observer {
            let size = tokio::fs::metadata(&path)
                .await
                .map(|metadata| metadata.len())
                .unwrap_or_default();
            observer
                .update(DemoDownloadProgress {
                    downloaded_bytes: size,
                    total_bytes: Some(size),
                })
                .await?;
        }
        Ok(path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[async_trait]
pub trait DemoDownloadObserver: Send + Sync + std::fmt::Debug {
    async fn update(&self, progress: DemoDownloadProgress) -> IntegrationResult<()>;
}

#[derive(Debug, Default)]
struct DownloadCancellationState {
    cancelled: AtomicBool,
    notify: Notify,
}

#[derive(Debug, Clone, Default)]
pub struct DownloadCancellation(Arc<DownloadCancellationState>);

impl DownloadCancellation {
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        self.0.notify.notify_waiters();
        self.0.notify.notify_one();
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let notified = self.0.notify.notified();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}

#[async_trait]
impl DemoDownloadPort for SteamWebClient {
    async fn download_archive(&self, request: DemoDownloadRequest) -> IntegrationResult<PathBuf> {
        self.download_archive_inner(request, DownloadCancellation::default(), None)
            .await
    }

    async fn download_archive_observed(
        &self,
        request: DemoDownloadRequest,
        cancellation: DownloadCancellation,
        observer: Option<Arc<dyn DemoDownloadObserver>>,
    ) -> IntegrationResult<PathBuf> {
        self.download_archive_inner(request, cancellation, observer)
            .await
    }
}

impl SteamWebClient {
    async fn download_archive_inner(
        &self,
        request: DemoDownloadRequest,
        cancellation: DownloadCancellation,
        observer: Option<Arc<dyn DemoDownloadObserver>>,
    ) -> IntegrationResult<PathBuf> {
        request.validate()?;
        if cancellation.is_cancelled() {
            return Err(IntegrationError::Cancelled);
        }
        if request.destination.exists() {
            return Err(IntegrationError::InvalidInput(
                "download destination already exists".to_owned(),
            ));
        }
        let parent = request
            .destination
            .parent()
            .filter(|path| path.is_dir())
            .ok_or_else(|| {
                IntegrationError::InvalidInput(
                    "download destination directory does not exist".to_owned(),
                )
            })?
            .to_path_buf();
        let response = tokio::select! {
            () = cancellation.cancelled() => return Err(IntegrationError::Cancelled),
            response = self.http.get(request.url).send() => response?,
        };
        if !response.status().is_success() {
            return Err(IntegrationError::HttpStatus {
                status: response.status().as_u16(),
                message: "demo download failed".to_owned(),
            });
        }
        let content_length = response.content_length();
        if content_length.is_some_and(|length| length > request.maximum_bytes) {
            return Err(IntegrationError::ResponseLimit(usize_limit(
                request.maximum_bytes,
            )));
        }
        let temporary = parent.join(format!(
            ".{}.partial.{}",
            request
                .destination
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("demo.bz2"),
            uuid::Uuid::new_v4(),
        ));
        if temporary.exists() {
            return Err(IntegrationError::InvalidInput(
                "temporary download path already exists".to_owned(),
            ));
        }
        let result = async {
            let mut output = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .await
                .map_err(|source| IntegrationError::Io {
                    path: temporary.clone(),
                    source,
                })?;
            let mut stream = response.bytes_stream();
            let mut written = 0_u64;
            loop {
                let chunk = tokio::select! {
                    () = cancellation.cancelled() => return Err(IntegrationError::Cancelled),
                    chunk = stream.next() => chunk,
                };
                let Some(chunk) = chunk else { break };
                let chunk = chunk?;
                written = written
                    .checked_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX))
                    .ok_or(IntegrationError::ResponseLimit(usize_limit(
                        request.maximum_bytes,
                    )))?;
                if written > request.maximum_bytes {
                    return Err(IntegrationError::ResponseLimit(usize_limit(
                        request.maximum_bytes,
                    )));
                }
                output
                    .write_all(&chunk)
                    .await
                    .map_err(|source| IntegrationError::Io {
                        path: temporary.clone(),
                        source,
                    })?;
                if let Some(observer) = &observer {
                    observer
                        .update(DemoDownloadProgress {
                            downloaded_bytes: written,
                            total_bytes: content_length,
                        })
                        .await?;
                }
            }
            output
                .flush()
                .await
                .map_err(|source| IntegrationError::Io {
                    path: temporary.clone(),
                    source,
                })?;
            output
                .sync_all()
                .await
                .map_err(|source| IntegrationError::Io {
                    path: temporary.clone(),
                    source,
                })?;
            if request.destination.exists() {
                return Err(IntegrationError::InvalidInput(
                    "download destination appeared during transfer".to_owned(),
                ));
            }
            tokio::fs::rename(&temporary, &request.destination)
                .await
                .map_err(|source| IntegrationError::Io {
                    path: request.destination.clone(),
                    source,
                })?;
            Ok::<_, IntegrationError>(())
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&temporary).await;
        }
        result?;
        Ok(request.destination)
    }
}

#[async_trait]
impl DemoDownloadPort for UnconfiguredSteamPort {
    async fn download_archive(&self, request: DemoDownloadRequest) -> IntegrationResult<PathBuf> {
        request.validate()?;
        Err(IntegrationError::NotConfigured {
            integration: "Steam demo download",
            message: "no Steam download provider is configured".to_owned(),
        })
    }
}
