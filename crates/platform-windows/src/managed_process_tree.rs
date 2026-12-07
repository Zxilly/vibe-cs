use std::{path::Path, time::Duration};

#[cfg(windows)]
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{PlatformError, PlatformResult, ProcessCancellation};

#[cfg(windows)]
mod piped;
mod spec;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod win32_process;
#[cfg(windows)]
mod win32_query;

#[cfg(windows)]
pub use piped::PipedProcessTree;
pub use spec::ProcessTreeSpec;

#[cfg(windows)]
use self::{
    spec::canonical_existing_file,
    win32_process::{
        HandleWait, OwnedWin32Handle, PROCESS_POLL_INTERVAL, assign_and_resume,
        create_kill_on_close_job, create_process, duplicate_handle, process_exit_code,
        terminate_job, terminate_process, terminate_process_if_running, wait_for_handle,
    },
    win32_query::{
        open_tracked_direct_child, query_direct_child_process_ids, query_job_process_ids,
        query_process_image, terminate_tracked_process,
    },
};

#[cfg(windows)]
const MAXIMUM_PROCESS_DISCOVERY_WAIT: Duration = Duration::from_secs(300);

/// Exit information for the primary process (HLAE in the capture pipeline).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessTreeExit {
    pub primary_process_id: u32,
    pub exit_code: u32,
}

/// Owns a primary process plus either its Job-owned descendants or one
/// identity-checked direct child retained by an explicit process handle.
#[derive(Debug)]
pub struct ManagedProcessTree {
    primary_process_id: u32,
    track_direct_child: bool,
    #[cfg(windows)]
    job: Option<OwnedWin32Handle>,
    #[cfg(windows)]
    primary_process: Option<OwnedWin32Handle>,
    #[cfg(windows)]
    tracked_direct_child: Arc<Mutex<Option<OwnedWin32Handle>>>,
    #[cfg(windows)]
    cancellation_watcher_stop: Arc<AtomicBool>,
    #[cfg(windows)]
    cancellation_watcher: Option<std::thread::JoinHandle<()>>,
}

impl ManagedProcessTree {
    /// Starts a suspended process, assigns it to a kill-on-close job, then resumes it.
    ///
    /// # Errors
    ///
    /// Returns [`PlatformError::Unsupported`] outside Windows.
    #[cfg(windows)]
    pub fn spawn(
        spec: &ProcessTreeSpec,
        cancellation: &ProcessCancellation,
    ) -> PlatformResult<Self> {
        if cancellation.is_cancelled() {
            return Err(PlatformError::Cancelled { process_id: None });
        }

        let job = create_kill_on_close_job()?;
        let primary_starts_suspended = !spec.track_direct_child;
        let (primary_process, primary_thread, primary_process_id) =
            create_process(spec, primary_starts_suspended, None)?;
        let launch_result = if primary_starts_suspended {
            assign_and_resume(&job, &primary_process, &primary_thread)
        } else {
            Ok(())
        };
        if let Err(error) = launch_result {
            let _ = terminate_process(&primary_process);
            let _ = terminate_job(&job);
            return Err(error);
        }
        drop(primary_thread);

        let watcher_job = duplicate_handle(&job)?;
        let watcher_primary = spec
            .track_direct_child
            .then(|| duplicate_handle(&primary_process))
            .transpose()?;
        let tracked_direct_child = Arc::new(Mutex::new(None));
        let watcher_direct_child = Arc::clone(&tracked_direct_child);
        let watcher_stop = Arc::new(AtomicBool::new(false));
        let watcher_stop_for_thread = Arc::clone(&watcher_stop);
        let watcher_cancellation = cancellation.clone();
        let watcher = std::thread::Builder::new()
            .name("vibe-cs-managed-process-tree".to_owned())
            .spawn(move || {
                while !watcher_stop_for_thread.load(Ordering::Acquire) {
                    if watcher_cancellation.is_cancelled() {
                        let _ = terminate_job(&watcher_job);
                        let _ = terminate_tracked_process(&watcher_direct_child);
                        if let Some(primary) = &watcher_primary {
                            let _ = terminate_process_if_running(primary);
                        }
                        return;
                    }
                    std::thread::sleep(PROCESS_POLL_INTERVAL);
                }
            })
            .map_err(|error| {
                let _ = terminate_job(&job);
                let _ = terminate_process_if_running(&primary_process);
                PlatformError::Windows(format!(
                    "starting managed process cancellation watcher failed: {error}"
                ))
            })?;

        Ok(Self {
            primary_process_id,
            track_direct_child: spec.track_direct_child,
            job: Some(job),
            primary_process: Some(primary_process),
            tracked_direct_child,
            cancellation_watcher_stop: watcher_stop,
            cancellation_watcher: Some(watcher),
        })
    }

    /// Reports that managed Windows process trees are unavailable.
    ///
    /// # Errors
    ///
    /// Always returns [`PlatformError::Unsupported`].
    #[cfg(not(windows))]
    pub fn spawn(
        _spec: &ProcessTreeSpec,
        _cancellation: &ProcessCancellation,
    ) -> PlatformResult<Self> {
        Err(PlatformError::Unsupported)
    }

    #[must_use]
    pub const fn primary_process_id(&self) -> u32 {
        self.primary_process_id
    }

    /// Waits for the primary process without releasing ownership of descendants.
    ///
    /// # Errors
    ///
    /// Returns a platform or cancellation error.
    #[cfg(windows)]
    pub async fn wait(
        &self,
        cancellation: &ProcessCancellation,
    ) -> PlatformResult<ProcessTreeExit> {
        let process = self.primary_process.as_ref().ok_or_else(|| {
            PlatformError::Windows("managed primary process handle is closed".to_owned())
        })?;
        loop {
            if cancellation.is_cancelled() {
                if let Some(job) = &self.job {
                    let _ = terminate_job(job);
                }
                let _ = terminate_tracked_process(&self.tracked_direct_child);
                if self.track_direct_child {
                    let _ = terminate_process_if_running(process);
                }
                return Err(PlatformError::Cancelled {
                    process_id: Some(self.primary_process_id),
                });
            }
            match wait_for_handle(process, 0)? {
                HandleWait::Signalled => {
                    if cancellation.is_cancelled() {
                        return Err(PlatformError::Cancelled {
                            process_id: Some(self.primary_process_id),
                        });
                    }
                    return Ok(ProcessTreeExit {
                        primary_process_id: self.primary_process_id,
                        exit_code: process_exit_code(process)?,
                    });
                }
                HandleWait::TimedOut => tokio::time::sleep(PROCESS_POLL_INTERVAL).await,
            }
        }
    }

    #[cfg(not(windows))]
    pub fn wait(
        &self,
        _cancellation: &ProcessCancellation,
    ) -> impl std::future::Future<Output = PlatformResult<ProcessTreeExit>> + Send + use<> {
        std::future::ready(Err(PlatformError::Unsupported))
    }

    /// Finds exactly one job member whose full executable path matches `expected_executable`.
    ///
    /// # Errors
    ///
    /// Rejects invalid paths, ambiguity, cancellation, and timeout.
    #[cfg(windows)]
    pub async fn wait_for_unique_process(
        &self,
        expected_executable: &Path,
        timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> PlatformResult<u32> {
        if timeout > MAXIMUM_PROCESS_DISCOVERY_WAIT {
            return Err(PlatformError::InvalidInput(format!(
                "managed process discovery timeout may not exceed {} seconds",
                MAXIMUM_PROCESS_DISCOVERY_WAIT.as_secs()
            )));
        }
        let expected_executable =
            canonical_existing_file(expected_executable, "expected job executable")?;
        let job = self.job.as_ref().ok_or_else(|| {
            PlatformError::Windows("managed process-tree job handle is closed".to_owned())
        })?;
        let deadline = tokio::time::Instant::now() + timeout;
        let mut observed_direct_children = BTreeSet::new();
        loop {
            if cancellation.is_cancelled() {
                let _ = terminate_job(job);
                let _ = terminate_tracked_process(&self.tracked_direct_child);
                if self.track_direct_child {
                    if let Ok(children) = query_direct_child_process_ids(self.primary_process_id) {
                        for process_id in children {
                            if let Ok(process) =
                                open_tracked_direct_child(process_id, &expected_executable)
                            {
                                let _ = terminate_process_if_running(&process);
                            }
                        }
                    }
                    if let Some(primary) = &self.primary_process {
                        let _ = terminate_process_if_running(primary);
                    }
                }
                return Err(PlatformError::Cancelled {
                    process_id: Some(self.primary_process_id),
                });
            }
            let mut matches = Vec::new();
            for process_id in query_job_process_ids(job)? {
                if let Some(actual_executable) = query_process_image(process_id)
                    && same_file::is_same_file(&actual_executable, &expected_executable)
                        .unwrap_or(false)
                {
                    matches.push(process_id);
                }
            }
            if matches.is_empty() && self.track_direct_child {
                let candidates = query_direct_child_process_ids(self.primary_process_id)?;
                for process_id in candidates {
                    if let Some(actual_executable) = query_process_image(process_id) {
                        observed_direct_children
                            .insert(format!("{process_id}:{}", actual_executable.display()));
                        if same_file::is_same_file(&actual_executable, &expected_executable)
                            .unwrap_or(false)
                        {
                            matches.push(process_id);
                        }
                    }
                }
                if let [process_id] = matches.as_slice() {
                    let process = open_tracked_direct_child(*process_id, &expected_executable)?;
                    let mut tracked = self.tracked_direct_child.lock().map_err(|_| {
                        PlatformError::Windows(
                            "tracked direct-child process lock was poisoned".to_owned(),
                        )
                    })?;
                    if tracked.is_some() {
                        return Err(PlatformError::InvalidInput(
                            "managed process tree already tracks a direct child".to_owned(),
                        ));
                    }
                    *tracked = Some(process);
                }
            }
            match matches.as_slice() {
                [process_id] => return Ok(*process_id),
                [] => {}
                _ => {
                    return Err(PlatformError::InvalidInput(format!(
                        "managed job contains multiple processes for {}",
                        expected_executable.display()
                    )));
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(PlatformError::ProcessNotFound(format!(
                    "unique managed process {} within {} ms; observed direct children: {}",
                    expected_executable.display(),
                    timeout.as_millis(),
                    if observed_direct_children.is_empty() {
                        "none".to_owned()
                    } else {
                        observed_direct_children
                            .into_iter()
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                )));
            }
            tokio::time::sleep(PROCESS_POLL_INTERVAL).await;
        }
    }

    #[cfg(not(windows))]
    pub fn wait_for_unique_process(
        &self,
        _expected_executable: &Path,
        _timeout: Duration,
        _cancellation: &ProcessCancellation,
    ) -> impl std::future::Future<Output = PlatformResult<u32>> + Send + use<> {
        std::future::ready(Err(PlatformError::Unsupported))
    }

    /// Explicitly terminates and closes the whole managed process tree.
    ///
    /// # Errors
    ///
    /// Returns a platform error if termination fails.
    #[cfg(windows)]
    pub fn close(mut self) -> PlatformResult<()> {
        self.shutdown()
    }

    /// Reports that managed Windows process trees are unavailable.
    ///
    /// # Errors
    ///
    /// Always returns [`PlatformError::Unsupported`].
    #[cfg(not(windows))]
    pub fn close(self) -> PlatformResult<()> {
        Err(PlatformError::Unsupported)
    }

    #[cfg(windows)]
    fn shutdown(&mut self) -> PlatformResult<()> {
        self.cancellation_watcher_stop
            .store(true, Ordering::Release);
        let termination = self.job.as_ref().map_or(Ok(()), terminate_job);
        let direct_child_termination = terminate_tracked_process(&self.tracked_direct_child);
        let primary_termination = if self.track_direct_child {
            self.primary_process
                .as_ref()
                .map_or(Ok(()), terminate_process_if_running)
        } else {
            Ok(())
        };
        if let Some(watcher) = self.cancellation_watcher.take() {
            let _ = watcher.join();
        }
        self.primary_process.take();
        self.job.take();
        termination
            .and(direct_child_termination)
            .and(primary_termination)
    }
}

#[cfg(windows)]
impl Drop for ManagedProcessTree {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
