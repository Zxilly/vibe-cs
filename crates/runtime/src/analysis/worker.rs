//! Integrity verification and one request/response exchange with the Demo Worker.
use std::{
    io::{self, BufReader, BufWriter, PipeReader, PipeWriter, Read as _, Write as _},
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::Arc,
    time::Duration,
};

use sha2::{Digest as _, Sha256};
#[cfg(not(windows))]
use tokio::process::Child as WorkerProcess;
use vibe_cs_application::{AnalysisCancellation, AnalysisProgressReporter};
use vibe_cs_demo::worker_protocol::{
    BUFFER_BYTES, REQUEST_BYTES, RESPONSE_BYTES, WorkerFailure, WorkerFailureCode, WorkerRequest,
    WorkerResponse, read_message, write_message,
};
use vibe_cs_domain::DomainError;
#[cfg(windows)]
use vibe_cs_platform_windows::{PipedProcessTree as WorkerProcess, ProcessTreeSpec};

const MAXIMUM_DEMO_WORKER_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoWorkerSidecar {
    path: PathBuf,
    expected_sha256: String,
    #[cfg(all(test, windows))]
    script: Option<PathBuf>,
}

impl DemoWorkerSidecar {
    /// Creates an integrity-pinned demo worker descriptor.
    ///
    /// # Errors
    ///
    /// Returns an error when the expected digest is not a lowercase or uppercase SHA-256 hex
    /// digest. File existence and identity are checked immediately before every launch.
    pub fn new(path: PathBuf, expected_sha256: impl Into<String>) -> Result<Self, String> {
        let expected_sha256 = expected_sha256.into();
        if expected_sha256.len() != 64
            || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("demo worker SHA-256 digest is invalid".to_owned());
        }
        Ok(Self {
            path,
            expected_sha256: expected_sha256.to_ascii_lowercase(),
            #[cfg(all(test, windows))]
            script: None,
        })
    }

    #[cfg(all(test, windows))]
    pub(super) fn for_script(script: &Path) -> Self {
        let system = PathBuf::from(std::env::var_os("SystemRoot").expect("Windows root"));
        let program = system.join("System32/cmd.exe");
        let digest = Sha256::digest(std::fs::read(&program).expect("system command interpreter"));
        let mut worker = Self::new(program, hex::encode(digest)).expect("worker descriptor");
        worker.script = Some(script.to_path_buf());
        worker
    }

    /// Revalidates the configured worker without launching it.
    ///
    /// The launch path performs the same check again and keeps the verified handles locked across
    /// process creation. This method exists for startup diagnostics and release-equivalent tests.
    ///
    /// # Errors
    ///
    /// Returns an error when the worker is missing, linked, replaced, oversized, or does not match
    /// the pinned SHA-256 digest.
    pub async fn verify_integrity(&self) -> Result<(), DomainError> {
        let guard = verify_demo_worker(self).await?;
        drop(guard);
        Ok(())
    }

    pub(super) async fn exchange<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        timeout: Duration,
        request: WorkerRequest,
        label: &str,
        progress: Option<Arc<dyn AnalysisProgressReporter>>,
        cancellation: AnalysisCancellation,
    ) -> Result<T, DomainError> {
        let cancelled = || DomainError::Conflict("analysis_cancelled_by_user".to_owned());
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let _verified_worker = verify_demo_worker(self).await?;
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let pipe_error =
            |error| DomainError::Internal(format!("unable to create worker pipe: {error}"));
        let (worker_input, input) = io::pipe().map_err(pipe_error)?;
        let (output, worker_output) = io::pipe().map_err(pipe_error)?;
        let mut child = self.spawn(worker_input, worker_output)?;
        let mut transfer = None;
        let result = tokio::select! {
            result = async {
                if let Some(progress) = progress {
                    progress.parser_started().await?;
                }
                transfer = Some(tokio::task::spawn_blocking(move || {
                    let mut input = BufWriter::new(input);
                    write_message(&mut input, REQUEST_BYTES, &request)?;
                    input.flush()?;
                    // The worker reads exactly one request before producing its response.
                    drop(input);
                    let output = BufReader::with_capacity(BUFFER_BYTES, output);
                    read_message::<WorkerResponse<T>>(output, RESPONSE_BYTES)
                }));
                let ((), message) = tokio::try_join!(
                    async {
                        let status = worker_exit(&mut child).await?;
                        if !status.success() {
                            return Err(DomainError::Internal(format!(
                                "demo worker exited unsuccessfully with {status}"
                            )));
                        }
                        Ok(())
                    },
                    async {
                        let message = transfer.as_mut().expect("transfer was started").await;
                        transfer.take();
                        message
                            .map_err(|error| DomainError::Internal(format!("worker transfer failed: {error}")))?
                            .map_err(|error| DomainError::Internal(format!("invalid {label} worker transfer: {error}")))
                    },
                )?;
                Ok(message)
            } => result,
            () = cancellation.cancelled() => Err(cancelled()),
            () = tokio::time::sleep(timeout) => Err(DomainError::Conflict(format!(
                "demo worker exceeded {} seconds and was terminated",
                timeout.as_secs()
            ))),
        };
        match result {
            Err(error) => {
                stop_worker(&mut child).await?;
                if let Some(transfer) = transfer {
                    let _ = transfer.await;
                }
                Err(error)
            }
            Ok(WorkerResponse::Success(value)) => Ok(value),
            Ok(WorkerResponse::Failure(error)) => Err(map_worker_failure(error)),
        }
    }

    #[cfg(windows)]
    fn spawn(&self, input: PipeReader, output: PipeWriter) -> Result<WorkerProcess, DomainError> {
        let spec = || -> vibe_cs_platform_windows::PlatformResult<WorkerProcess> {
            let mut spec = ProcessTreeSpec::new(&self.path)?;
            if let Some(backend) = std::env::var_os("VIBE_CS_DEMO_BACKEND") {
                spec = spec.environment_override("VIBE_CS_DEMO_BACKEND", backend)?;
            }
            #[cfg(test)]
            if let Some(script) = &self.script {
                spec = spec
                    .current_dir(script.parent().expect("script directory"))?
                    .arg("/D")?
                    .arg("/C")?
                    .arg(script.file_name().expect("script name"))?;
            }
            WorkerProcess::spawn(&spec, input, output)
        };
        spec()
            .map_err(|error| DomainError::Internal(format!("unable to start demo worker: {error}")))
    }

    #[cfg(not(windows))]
    fn spawn(&self, input: PipeReader, output: PipeWriter) -> Result<WorkerProcess, DomainError> {
        use std::process::Stdio;

        tokio::process::Command::new(&self.path)
            .stdin(Stdio::from(input))
            .stdout(Stdio::from(output))
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| DomainError::Internal(format!("unable to start demo worker: {error}")))
    }
}

#[derive(Debug)]
struct VerifiedDemoWorker {
    _file: std::fs::File,
    _parent: std::fs::File,
}

async fn worker_exit(child: &mut WorkerProcess) -> Result<ExitStatus, DomainError> {
    let status = child.wait().await.map_err(|error| {
        DomainError::Internal(format!("unable to wait for demo worker: {error}"))
    })?;
    #[cfg(windows)]
    close_worker_job(child)?;
    Ok(status)
}

#[cfg(windows)]
fn close_worker_job(child: &mut WorkerProcess) -> Result<(), DomainError> {
    child.terminate().map_err(|error| {
        DomainError::CleanupFailed(format!(
            "demo worker process tree could not be terminated: {error}"
        ))
    })
}

#[cfg(windows)]
async fn stop_worker(child: &mut WorkerProcess) -> Result<(), DomainError> {
    close_worker_job(child)?;
    child.wait().await.map(|_| ()).map_err(|error| {
        DomainError::CleanupFailed(format!("demo worker could not be reaped: {error}"))
    })
}

#[cfg(not(windows))]
async fn stop_worker(child: &mut WorkerProcess) -> Result<(), DomainError> {
    let kill_error = child.kill().await.err();
    match child.wait().await {
        Ok(_) => Ok(()),
        Err(wait_error) => Err(DomainError::CleanupFailed(match kill_error {
            Some(kill_error) => {
                format!("demo worker could not be killed ({kill_error}) or reaped ({wait_error})")
            }
            None => format!("demo worker could not be reaped: {wait_error}"),
        })),
    }
}

fn map_worker_failure(failure: WorkerFailure) -> DomainError {
    match failure.code {
        WorkerFailureCode::NotFound => DomainError::NotFound(failure.message),
        WorkerFailureCode::InvalidInput
        | WorkerFailureCode::ParseError
        | WorkerFailureCode::ResourceLimit => DomainError::InvalidInput(failure.message),
        WorkerFailureCode::Cancelled => DomainError::Conflict(failure.message),
        WorkerFailureCode::DependencyUnavailable => {
            DomainError::DependencyUnavailable(failure.message)
        }
        WorkerFailureCode::InternalError => DomainError::Internal(failure.message),
    }
}

async fn verify_demo_worker(worker: &DemoWorkerSidecar) -> Result<VerifiedDemoWorker, DomainError> {
    let worker = worker.clone();
    tokio::task::spawn_blocking(move || verify_demo_worker_sync(&worker))
        .await
        .map_err(|error| {
            DomainError::Internal(format!("demo worker integrity task failed: {error}"))
        })?
}

fn verify_demo_worker_sync(worker: &DemoWorkerSidecar) -> Result<VerifiedDemoWorker, DomainError> {
    let (mut file, parent) = open_locked_demo_worker(&worker.path).map_err(|error| {
        DomainError::DependencyUnavailable(format!("unable to lock demo worker: {error}"))
    })?;
    let metadata = file.metadata().map_err(|error| {
        DomainError::DependencyUnavailable(format!("unable to inspect demo worker: {error}"))
    })?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAXIMUM_DEMO_WORKER_BYTES {
        return Err(DomainError::DependencyUnavailable(
            "demo worker is not a bounded regular file".to_owned(),
        ));
    }
    if linked_or_reparse(&worker.path)? {
        return Err(DomainError::DependencyUnavailable(
            "demo worker must not be a link or reparse point".to_owned(),
        ));
    }

    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
    let mut read_bytes = 0_u64;
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            DomainError::DependencyUnavailable(format!("unable to verify demo worker: {error}"))
        })?;
        if read == 0 {
            break;
        }
        read_bytes = read_bytes
            .checked_add(read as u64)
            .ok_or_else(|| DomainError::Internal("demo worker size overflow".to_owned()))?;
        if read_bytes > MAXIMUM_DEMO_WORKER_BYTES {
            return Err(DomainError::DependencyUnavailable(
                "demo worker exceeds its integrity size limit".to_owned(),
            ));
        }
        hash.update(&buffer[..read]);
    }
    if read_bytes != metadata.len()
        || !hex::encode(hash.finalize()).eq_ignore_ascii_case(&worker.expected_sha256)
    {
        return Err(DomainError::DependencyUnavailable(
            "demo worker failed its integrity check".to_owned(),
        ));
    }
    let open_handle = same_file::Handle::from_file(file.try_clone().map_err(|error| {
        DomainError::DependencyUnavailable(format!("unable to clone demo worker handle: {error}"))
    })?)
    .map_err(|error| {
        DomainError::DependencyUnavailable(format!("unable to identify demo worker: {error}"))
    })?;
    let named_handle = same_file::Handle::from_path(&worker.path).map_err(|error| {
        DomainError::DependencyUnavailable(format!("unable to re-open demo worker: {error}"))
    })?;
    if open_handle != named_handle || linked_or_reparse(&worker.path)? {
        return Err(DomainError::DependencyUnavailable(
            "demo worker changed during integrity verification".to_owned(),
        ));
    }
    Ok(VerifiedDemoWorker {
        _file: file,
        _parent: parent,
    })
}

fn open_locked_demo_worker(path: &Path) -> std::io::Result<(std::fs::File, std::fs::File)> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("demo worker has no parent"))?;
    let mut file_options = std::fs::OpenOptions::new();
    file_options.read(true);
    let mut parent_options = std::fs::OpenOptions::new();
    parent_options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        file_options.share_mode(FILE_SHARE_READ);
        parent_options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    Ok((file_options.open(path)?, parent_options.open(parent)?))
}

fn linked_or_reparse(path: &Path) -> Result<bool, DomainError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        DomainError::DependencyUnavailable(format!("unable to inspect demo worker path: {error}"))
    })?;
    if metadata.file_type().is_symlink() {
        return Ok(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_limits_keep_the_worker_error_message() {
        assert!(matches!(
            map_worker_failure(WorkerFailure {
                code: WorkerFailureCode::ResourceLimit,
                message: "bounded worker limit reached".to_owned(),
            }),
            DomainError::InvalidInput(message) if message == "bounded worker limit reached"
        ));
    }

    #[test]
    fn demo_worker_descriptor_requires_a_sha256_digest() {
        assert!(DemoWorkerSidecar::new(PathBuf::from("worker.exe"), "not-a-digest").is_err());
        assert!(DemoWorkerSidecar::new(PathBuf::from("worker.exe"), "a".repeat(64)).is_ok());
    }

    #[test]
    fn demo_worker_integrity_is_bound_to_the_locked_file() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("vibe-cs-demo-worker.exe");
        std::fs::write(&path, b"integrity checked worker").expect("worker fixture");
        let digest = hex::encode(Sha256::digest(b"integrity checked worker"));
        let worker = DemoWorkerSidecar::new(path.clone(), digest).expect("worker descriptor");
        let guard = verify_demo_worker_sync(&worker).expect("verified worker");

        #[cfg(windows)]
        assert!(
            std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&path)
                .is_err(),
            "the verified executable must remain immutable through process launch"
        );
        drop(guard);
        std::fs::write(&path, b"tampered worker").expect("replace fixture after unlock");
        assert!(verify_demo_worker_sync(&worker).is_err());
    }
}
