use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use notify::Watcher;
use tokio::sync::{RwLock, mpsc, oneshot};
use vibe_cs_application::{DemoWatchPort, DemoWatchStatus, EventHub};
use vibe_cs_domain::DomainError;

mod roots;
mod scan;
#[cfg(test)]
mod tests;

use self::roots::{configure_roots, is_relevant_event_path};
use self::scan::{ScanMode, scan_and_update};

const MAXIMUM_WATCH_ROOTS: usize = 64;
const DEBOUNCE_INTERVAL: Duration = Duration::from_millis(500);
const PERIODIC_RECONCILIATION: Duration = Duration::from_secs(30);
const FULL_RECONCILIATION: Duration = Duration::from_mins(30);

#[derive(Debug)]
enum WatchCommand {
    Reconfigure {
        paths: Vec<String>,
        wait_for_scan: bool,
        response: oneshot::Sender<DemoWatchStatus>,
    },
    Rescan {
        response: oneshot::Sender<DemoWatchStatus>,
    },
}

/// Long-lived, hot-reloadable demo directory watcher.
#[derive(Debug)]
pub struct RuntimeDemoWatchPort {
    commands: mpsc::Sender<WatchCommand>,
    status: Arc<RwLock<DemoWatchStatus>>,
}

impl RuntimeDemoWatchPort {
    pub async fn start(
        storage: vibe_cs_storage::Storage,
        events: EventHub,
        initial_paths: Vec<String>,
    ) -> Self {
        let (commands, receiver) = mpsc::channel(32);
        let status = Arc::new(RwLock::new(DemoWatchStatus::default()));
        tokio::spawn(run_watch_loop(
            storage,
            events,
            receiver,
            Arc::clone(&status),
        ));
        let manager = Self { commands, status };
        if let Err(error) = manager
            .request(|response| WatchCommand::Reconfigure {
                paths: initial_paths,
                wait_for_scan: true,
                response,
            })
            .await
        {
            tracing::error!(%error, "unable to start demo directory watcher");
        }
        manager
    }

    async fn request(
        &self,
        command: impl FnOnce(oneshot::Sender<DemoWatchStatus>) -> WatchCommand,
    ) -> Result<DemoWatchStatus, DomainError> {
        let (response, receiver) = oneshot::channel();
        self.commands
            .send(command(response))
            .await
            .map_err(|_| DomainError::Internal("demo directory watcher has stopped".to_owned()))?;
        receiver.await.map_err(|_| {
            DomainError::Internal("demo directory watcher stopped before replying".to_owned())
        })
    }
}

#[async_trait]
impl DemoWatchPort for RuntimeDemoWatchPort {
    async fn reconfigure(&self, paths: Vec<String>) -> Result<DemoWatchStatus, DomainError> {
        if paths.len() > MAXIMUM_WATCH_ROOTS
            || paths
                .iter()
                .any(|path| path.trim().is_empty() || !Path::new(path).is_absolute())
        {
            return Err(DomainError::InvalidInput(format!(
                "watch configuration requires no more than {MAXIMUM_WATCH_ROOTS} absolute directories"
            )));
        }
        self.request(|response| WatchCommand::Reconfigure {
            paths,
            wait_for_scan: false,
            response,
        })
        .await
    }

    async fn rescan(&self) -> Result<DemoWatchStatus, DomainError> {
        self.request(|response| WatchCommand::Rescan { response })
            .await
    }

    async fn status(&self) -> DemoWatchStatus {
        self.status.read().await.clone()
    }
}

async fn run_watch_loop(
    storage: vibe_cs_storage::Storage,
    events: EventHub,
    mut commands: mpsc::Receiver<WatchCommand>,
    status: Arc<RwLock<DemoWatchStatus>>,
) {
    let (notify_sender_guard, mut notify_receiver) = mpsc::channel(1_024);
    let callback_sender = notify_sender_guard.clone();
    let overflowed = Arc::new(AtomicBool::new(false));
    let callback_overflowed = Arc::clone(&overflowed);
    let mut watcher = match notify::recommended_watcher(move |event| {
        if callback_sender.try_send(event).is_err() {
            callback_overflowed.store(true, Ordering::Release);
        }
    }) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            status.write().await.last_error =
                Some(format!("watcher initialization failed: {error}"));
            None
        }
    };
    let mut requested_paths = Vec::new();
    let mut active_roots = Vec::new();
    let mut known_roots = HashMap::new();
    let mut dirty = false;
    let mut changed_paths = HashSet::new();
    let mut last_change = tokio::time::Instant::now();
    let mut last_reconciliation = tokio::time::Instant::now();
    let mut last_full_reconciliation = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(DEBOUNCE_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { break; };
                match command {
                    WatchCommand::Reconfigure { paths, wait_for_scan, response } => {
                        let mut response = Some(response);
                        requested_paths = paths;
                        active_roots = configure_roots(
                            watcher.as_mut(),
                            &active_roots,
                            &requested_paths,
                            &mut known_roots,
                            &status,
                        ).await;
                        // Configuration is the command's acknowledgement boundary. A full
                        // import can legitimately take minutes for a tournament directory;
                        // keeping the HTTP config write attached to that scan made the client
                        // time out after the config had already been persisted. The watcher
                        // owns the scan below and publishes completion through status/events.
                        if !wait_for_scan && let Some(response) = response.take() {
                            let _ = response.send(status.read().await.clone());
                        }
                        scan_and_update(
                            &storage,
                            &events,
                            &active_roots,
                            ScanMode::Full,
                            &status,
                        ).await;
                        events.publish("demo_watch", "configured", None);
                        if wait_for_scan && let Some(response) = response.take() {
                            let _ = response.send(status.read().await.clone());
                        }
                        last_reconciliation = tokio::time::Instant::now();
                        last_full_reconciliation = last_reconciliation;
                        dirty = false;
                        changed_paths.clear();
                    }
                    WatchCommand::Rescan { response } => {
                        active_roots = configure_roots(
                            watcher.as_mut(),
                            &active_roots,
                            &requested_paths,
                            &mut known_roots,
                            &status,
                        ).await;
                        scan_and_update(
                            &storage,
                            &events,
                            &active_roots,
                            ScanMode::Full,
                            &status,
                        ).await;
                        let _ = response.send(status.read().await.clone());
                        last_reconciliation = tokio::time::Instant::now();
                        last_full_reconciliation = last_reconciliation;
                        dirty = false;
                        changed_paths.clear();
                    }
                }
            }
            event = notify_receiver.recv() => {
                match event {
                    Some(Ok(event)) if event.paths.iter().any(|path| is_relevant_event_path(path, &active_roots)) => {
                        status.write().await.last_event_at = Some(Utc::now());
                        changed_paths.extend(
                            event
                                .paths
                                .into_iter()
                                .filter(|path| active_roots.iter().any(|root| path.starts_with(root))),
                        );
                        dirty = true;
                        last_change = tokio::time::Instant::now();
                    }
                    Some(Ok(_)) | None => {}
                    Some(Err(error)) => {
                        let message = format!("filesystem notification failed: {error}");
                        status.write().await.last_error = Some(message.clone());
                        events.publish("demo_watch", "error", None);
                        tracing::warn!(%error, "demo filesystem notification failed");
                    }
                }
            }
            _ = tick.tick() => {
                let now = tokio::time::Instant::now();
                let notifications_overflowed = overflowed.swap(false, Ordering::AcqRel);
                if notifications_overflowed
                    || (dirty && now.duration_since(last_change) >= DEBOUNCE_INTERVAL)
                {
                    let mode = if notifications_overflowed {
                        ScanMode::Full
                    } else {
                        ScanMode::Changed(std::mem::take(&mut changed_paths))
                    };
                    scan_and_update(&storage, &events, &active_roots, mode, &status).await;
                    dirty = false;
                    last_reconciliation = now;
                    if notifications_overflowed {
                        last_full_reconciliation = now;
                    }
                } else if now.duration_since(last_reconciliation) >= PERIODIC_RECONCILIATION {
                    active_roots = configure_roots(
                        watcher.as_mut(),
                        &active_roots,
                        &requested_paths,
                        &mut known_roots,
                        &status,
                    ).await;
                    let full = now.duration_since(last_full_reconciliation) >= FULL_RECONCILIATION;
                    scan_and_update(
                        &storage,
                        &events,
                        &active_roots,
                        if full { ScanMode::Full } else { ScanMode::Incremental },
                        &status,
                    ).await;
                    last_reconciliation = now;
                    if full {
                        last_full_reconciliation = now;
                    }
                }
            }
        }
    }

    if let Some(watcher) = watcher.as_mut() {
        for root in &active_roots {
            let _ = watcher.unwatch(root);
        }
    }
    drop(notify_sender_guard);
    status.write().await.running = false;
}
