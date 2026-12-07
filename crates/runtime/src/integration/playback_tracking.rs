use std::{
    process::Stdio,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
};

use cap_std::fs::{Dir, File as CapabilityFile};
use uuid::Uuid;
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::LaunchCommand;

#[derive(Debug)]
pub(super) enum TrackedPlaybackState {
    Idle,
    Launching {
        token: Uuid,
        signal: Arc<PlaybackLaunchSignal>,
    },
    Active {
        token: Uuid,
        process_id: u32,
        child: Box<tokio::process::Child>,
    },
    Stopping {
        token: Uuid,
        process_id: u32,
        signal: Arc<PlaybackStopSignal>,
    },
    Stopped {
        token: Uuid,
        process_id: u32,
    },
}

#[derive(Debug)]
pub(super) struct PlaybackLaunchSignal {
    cancelled: AtomicBool,
    pub(super) completion: tokio::sync::watch::Sender<bool>,
}

impl Default for PlaybackLaunchSignal {
    fn default() -> Self {
        let (completion, _) = tokio::sync::watch::channel(false);
        Self {
            cancelled: AtomicBool::new(false),
            completion,
        }
    }
}

impl PlaybackLaunchSignal {
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn complete(&self) {
        self.completion.send_replace(true);
    }

    pub(super) async fn wait(&self) {
        let mut completion = self.completion.subscribe();
        if *completion.borrow() {
            return;
        }
        completion
            .changed()
            .await
            .expect("playback launch completion sender remains alive");
    }
}

#[derive(Debug)]
pub(super) struct PlaybackStopSignal {
    pub(super) completion: tokio::sync::watch::Sender<bool>,
}

impl Default for PlaybackStopSignal {
    fn default() -> Self {
        let (completion, _) = tokio::sync::watch::channel(false);
        Self { completion }
    }
}

impl PlaybackStopSignal {
    fn complete(&self) {
        self.completion.send_replace(true);
    }

    pub(super) async fn wait(&self) {
        let mut completion = self.completion.subscribe();
        if *completion.borrow() {
            return;
        }
        completion
            .changed()
            .await
            .expect("playback stop completion sender remains alive");
    }
}

#[derive(Debug)]
pub(super) struct TrackedPlaybackLaunch {
    state: Arc<StdMutex<TrackedPlaybackState>>,
    token: Uuid,
    pub(super) signal: Arc<PlaybackLaunchSignal>,
    armed: bool,
}

impl TrackedPlaybackLaunch {
    pub(super) fn reserve(
        state: Arc<StdMutex<TrackedPlaybackState>>,
        token: Uuid,
    ) -> Result<Self, DomainError> {
        let signal = {
            let mut tracked = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !matches!(
                &*tracked,
                TrackedPlaybackState::Idle | TrackedPlaybackState::Stopped { .. }
            ) {
                return Err(DomainError::Conflict(
                    "a managed playback process is already tracked".to_owned(),
                ));
            }
            let signal = Arc::new(PlaybackLaunchSignal::default());
            *tracked = TrackedPlaybackState::Launching {
                token,
                signal: Arc::clone(&signal),
            };
            signal
        };
        Ok(Self {
            state,
            token,
            signal,
            armed: true,
        })
    }

    pub(super) fn ensure_not_cancelled(&self) -> Result<(), DomainError> {
        if self.signal.is_cancelled() {
            Err(DomainError::Conflict(
                "managed playback launch was cancelled before the process started".to_owned(),
            ))
        } else {
            Ok(())
        }
    }

    pub(super) fn activate(
        mut self,
        child: tokio::process::Child,
    ) -> Result<(u32, bool), DomainError> {
        let process_id = child.id().ok_or_else(|| {
            DomainError::Internal(
                "managed playback process started without an identifier".to_owned(),
            )
        })?;
        let mut tracked = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(
            &*tracked,
            TrackedPlaybackState::Launching { token, signal }
                if *token == self.token && Arc::ptr_eq(signal, &self.signal)
        ) {
            return Err(DomainError::Conflict(
                "managed playback launch identity changed before activation".to_owned(),
            ));
        }
        let cancelled = self.signal.is_cancelled();
        *tracked = TrackedPlaybackState::Active {
            token: self.token,
            process_id,
            child: Box::new(child),
        };
        drop(tracked);
        self.armed = false;
        self.signal.complete();
        Ok((process_id, cancelled))
    }
}

impl Drop for TrackedPlaybackLaunch {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut tracked = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(
            &*tracked,
            TrackedPlaybackState::Launching { token, signal }
                if *token == self.token && Arc::ptr_eq(signal, &self.signal)
        ) {
            *tracked = TrackedPlaybackState::Idle;
        }
        drop(tracked);
        self.signal.complete();
    }
}

#[derive(Debug)]
pub(super) struct TrackedPlaybackStop {
    state: Arc<StdMutex<TrackedPlaybackState>>,
    token: Uuid,
    pub(super) process_id: u32,
    child: Option<Box<tokio::process::Child>>,
    pub(super) signal: Arc<PlaybackStopSignal>,
    armed: bool,
}

impl TrackedPlaybackStop {
    pub(super) fn begin(
        state: Arc<StdMutex<TrackedPlaybackState>>,
        token: Uuid,
    ) -> Result<Self, DomainError> {
        let (process_id, child, signal) = {
            let mut tracked = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let previous = std::mem::replace(&mut *tracked, TrackedPlaybackState::Idle);
            match previous {
                TrackedPlaybackState::Active {
                    token: active,
                    process_id,
                    child,
                } if active == token => {
                    let signal = Arc::new(PlaybackStopSignal::default());
                    *tracked = TrackedPlaybackState::Stopping {
                        token,
                        process_id,
                        signal: Arc::clone(&signal),
                    };
                    (process_id, child, signal)
                }
                other => {
                    *tracked = other;
                    return Err(DomainError::Conflict(
                        "playback session token does not match an active tracked process"
                            .to_owned(),
                    ));
                }
            }
        };
        Ok(Self {
            state,
            token,
            process_id,
            child: Some(child),
            signal,
            armed: true,
        })
    }

    pub(super) fn child_mut(&mut self) -> &mut tokio::process::Child {
        self.child
            .as_deref_mut()
            .expect("armed playback stop always owns its child handle")
    }

    pub(super) fn complete(mut self) {
        let mut tracked = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(
            &*tracked,
            TrackedPlaybackState::Stopping { token, process_id, signal }
                if *token == self.token && *process_id == self.process_id
                    && Arc::ptr_eq(signal, &self.signal)
        ) {
            *tracked = TrackedPlaybackState::Stopped {
                token: self.token,
                process_id: self.process_id,
            };
        }
        drop(tracked);
        drop(self.child.take());
        self.armed = false;
        self.signal.complete();
    }
}

impl Drop for TrackedPlaybackStop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let Some(child) = self.child.take() else {
            return;
        };
        let mut tracked = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(
            &*tracked,
            TrackedPlaybackState::Stopping { token, process_id, signal }
                if *token == self.token && *process_id == self.process_id
                    && Arc::ptr_eq(signal, &self.signal)
        ) {
            *tracked = TrackedPlaybackState::Active {
                token: self.token,
                process_id: self.process_id,
                child,
            };
        }
        drop(tracked);
        self.signal.complete();
    }
}

#[derive(Debug)]
pub(super) struct PlaybackLaunchGuard {
    pub(super) _directory: Dir,
    pub(super) _file: CapabilityFile,
}

pub(super) fn spawn_managed_playback(
    command: &LaunchCommand,
) -> Result<tokio::process::Child, DomainError> {
    let mut process = tokio::process::Command::new(&command.program);
    process
        .args(&command.args)
        .envs(&command.environment)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(directory) = command.program.parent() {
        process.current_dir(directory);
    }
    process.spawn().map_err(|error| {
        DomainError::DependencyUnavailable(format!(
            "unable to launch managed playback with {}: {error}",
            command.program.display()
        ))
    })
}

pub(super) fn playback_child_error(
    operation: &str,
    process_id: u32,
    error: &std::io::Error,
) -> DomainError {
    DomainError::DependencyUnavailable(format!(
        "unable to {operation} exact playback process {process_id}: {error}"
    ))
}
