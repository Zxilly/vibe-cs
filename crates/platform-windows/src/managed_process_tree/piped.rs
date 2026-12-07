use super::{
    spec::ProcessTreeSpec,
    win32_process::{
        HandleWait, InheritedStdio, OwnedWin32Handle, PROCESS_POLL_INTERVAL, assign_and_resume,
        create_kill_on_close_job, create_process, process_exit_code, terminate_job,
        terminate_process_if_running, wait_for_handle,
    },
};
use crate::PlatformResult;

/// An executable with connected standard streams and job-owned descendants.
#[derive(Debug)]
pub struct PipedProcessTree {
    job: Option<OwnedWin32Handle>,
    process: OwnedWin32Handle,
}

impl PipedProcessTree {
    /// Starts the executable in a job before it can run or inherit handles to children.
    ///
    /// # Errors
    /// Returns an error if the pipes, job, or executable cannot be prepared or started.
    pub fn spawn(
        spec: &ProcessTreeSpec,
        stdin: std::io::PipeReader,
        stdout: std::io::PipeWriter,
    ) -> PlatformResult<Self> {
        let job = create_kill_on_close_job()?;
        let inherited = InheritedStdio::new(&stdin, &stdout)?;
        drop((stdin, stdout));
        let (process, thread, _) = create_process(spec, true, Some(&inherited))?;
        drop(inherited);
        if let Err(error) = assign_and_resume(&job, &process, &thread) {
            let _ = terminate_process_if_running(&process);
            return Err(error);
        }
        Ok(Self {
            job: Some(job),
            process,
        })
    }

    /// Waits for the executable to exit. The job remains owned until terminated or dropped.
    ///
    /// # Errors
    /// Returns an error if the primary process cannot be waited on.
    pub async fn wait(&self) -> PlatformResult<std::process::ExitStatus> {
        use std::os::windows::process::ExitStatusExt as _;

        while matches!(wait_for_handle(&self.process, 0)?, HandleWait::TimedOut) {
            tokio::time::sleep(PROCESS_POLL_INTERVAL).await;
        }
        process_exit_code(&self.process).map(std::process::ExitStatus::from_raw)
    }

    /// Terminates the job and releases its handle, including any descendants retaining a pipe.
    ///
    /// # Errors
    /// Returns an error if the explicit job termination fails.
    pub fn terminate(&mut self) -> PlatformResult<()> {
        self.job.take().map_or(Ok(()), |job| terminate_job(&job))
    }
}
