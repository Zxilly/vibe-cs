use std::time::Duration;

use windows::{
    Win32::{
        Foundation::{
            CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE,
            WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
                DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
                GetExitCodeProcess, InitializeProcThreadAttributeList,
                LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
                STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::{HRESULT, PCWSTR, PWSTR},
};

use super::spec::{
    MAXIMUM_WINDOWS_STRING_UTF16, ProcessTreeSpec, build_environment_block, quote_windows_argument,
    wide_nul,
};
use crate::{PlatformError, PlatformResult};

pub(super) const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(20);
const MANAGED_TERMINATION_EXIT_CODE: u32 = 1_223;

pub(super) struct InheritedStdio {
    _handles: [OwnedWin32Handle; 3],
    handles: Box<[HANDLE; 3]>,
    attributes: Box<[usize]>,
}

impl InheritedStdio {
    pub(super) fn new(
        stdin: &std::io::PipeReader,
        stdout: &std::io::PipeWriter,
    ) -> PlatformResult<Self> {
        use std::os::windows::io::AsRawHandle as _;

        let null = std::fs::OpenOptions::new()
            .write(true)
            .open(r"\\.\NUL")
            .map_err(|error| {
                PlatformError::Windows(format!("opening null process stderr failed: {error}"))
            })?;
        let owned = [
            stdin.as_raw_handle(),
            stdout.as_raw_handle(),
            null.as_raw_handle(),
        ]
        .map(|handle| duplicate_raw_handle(HANDLE(handle), true));
        let [stdin, stdout, stderr] = owned;
        let owned = [stdin?, stdout?, stderr?];
        let handles = Box::new(std::array::from_fn(|i| owned[i].raw()));
        let mut size = 0;
        // SAFETY: the null first argument requests the allocation size only.
        match unsafe { InitializeProcThreadAttributeList(None, 1, None, &raw mut size) } {
            Err(error) if error.code() == HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0) => {}
            Err(error) => return Err(win32_error("sizing process handle attributes", &error)),
            Ok(()) => {
                return Err(PlatformError::Windows(
                    "missing process attribute allocation size".to_owned(),
                ));
            }
        }
        let mut attributes = vec![0_usize; size.div_ceil(size_of::<usize>())].into_boxed_slice();
        // SAFETY: `attributes` provides aligned storage for at least the requested byte count.
        unsafe {
            InitializeProcThreadAttributeList(
                Some(LPPROC_THREAD_ATTRIBUTE_LIST(attributes.as_mut_ptr().cast())),
                1,
                None,
                &raw mut size,
            )
        }
        .map_err(|error| win32_error("initializing process handle attributes", &error))?;
        let inherited = Self {
            _handles: owned,
            handles,
            attributes,
        };
        // SAFETY: the attribute list is initialized and the handle array stays live through launch.
        unsafe {
            UpdateProcThreadAttribute(
                inherited.attribute_list(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(inherited.handles.as_ptr().cast()),
                size_of_val(&*inherited.handles),
                None,
                None,
            )
        }
        .map_err(|error| win32_error("restricting inherited process handles", &error))?;
        Ok(inherited)
    }

    fn attribute_list(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.attributes.as_ptr().cast_mut().cast())
    }
}

impl Drop for InheritedStdio {
    fn drop(&mut self) {
        // SAFETY: this instance owns the initialized list and its backing storage.
        unsafe { DeleteProcThreadAttributeList(self.attribute_list()) };
    }
}

#[derive(Debug)]
pub(super) struct OwnedWin32Handle(isize);

impl OwnedWin32Handle {
    pub(super) fn new(handle: HANDLE, operation: &str) -> PlatformResult<Self> {
        if handle.is_invalid() {
            return Err(PlatformError::Windows(format!(
                "{operation} returned an invalid handle"
            )));
        }
        Ok(Self(handle.0 as isize))
    }

    pub(super) fn raw(&self) -> HANDLE {
        HANDLE(self.0 as *mut std::ffi::c_void)
    }
}

impl Drop for OwnedWin32Handle {
    fn drop(&mut self) {
        // SAFETY: this instance exclusively owns the valid Win32 handle.
        let _ = unsafe { CloseHandle(self.raw()) };
    }
}

pub(super) fn create_kill_on_close_job() -> PlatformResult<OwnedWin32Handle> {
    // SAFETY: null security attributes and name request an unnamed job with default security.
    let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map_err(|error| win32_error("creating managed process job", &error))?;
    let handle = OwnedWin32Handle::new(handle, "creating managed process job")?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = u32::try_from(std::mem::size_of_val(&limits)).map_err(|_| {
        PlatformError::Windows("job limit information size did not fit u32".to_owned())
    })?;
    // SAFETY: the pointer and byte length refer to `limits` for the duration of the call.
    unsafe {
        SetInformationJobObject(
            handle.raw(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size,
        )
    }
    .map_err(|error| win32_error("enabling kill-on-close job limit", &error))?;
    Ok(handle)
}

pub(super) fn create_process(
    spec: &ProcessTreeSpec,
    suspended: bool,
    inherited: Option<&InheritedStdio>,
) -> PlatformResult<(OwnedWin32Handle, OwnedWin32Handle, u32)> {
    let mut command_line = quote_windows_argument(spec.program.as_os_str());
    for argument in &spec.args {
        command_line.push(u16::from(b' '));
        command_line.extend(quote_windows_argument(argument));
    }
    command_line.push(0);
    if command_line.len() > MAXIMUM_WINDOWS_STRING_UTF16 {
        return Err(PlatformError::InvalidInput(
            "managed process command line exceeds the Windows UTF-16 limit".to_owned(),
        ));
    }
    let application_name = wide_nul(spec.program.as_os_str());
    let current_directory = wide_nul(spec.current_dir.as_os_str());
    let environment = build_environment_block(spec)?;
    let mut startup = STARTUPINFOW {
        cb: u32::try_from(std::mem::size_of::<STARTUPINFOW>()).map_err(|_| {
            PlatformError::Windows("startup information size did not fit u32".to_owned())
        })?,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    let mut creation_flags = CREATE_UNICODE_ENVIRONMENT;
    if suspended {
        creation_flags |= CREATE_SUSPENDED;
    }
    let mut extended_startup;
    let startup_ptr = if let Some(streams) = inherited {
        creation_flags |= EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW;
        let [stdin, stdout, stderr] = *streams.handles;
        extended_startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: u32::try_from(size_of::<STARTUPINFOEXW>()).expect("startup info is bounded"),
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: stdin,
                hStdOutput: stdout,
                hStdError: stderr,
                ..startup
            },
            lpAttributeList: streams.attribute_list(),
        };
        &raw mut extended_startup.StartupInfo
    } else {
        &raw mut startup
    };
    // SAFETY: all pointers reference live, NUL-terminated mutable buffers and output structs;
    // the extended startup info permits inheritance of its three explicit handles only.
    unsafe {
        CreateProcessW(
            PCWSTR(application_name.as_ptr()),
            Some(PWSTR(command_line.as_mut_ptr())),
            None,
            None,
            inherited.is_some(),
            creation_flags,
            Some(environment.as_ptr().cast()),
            PCWSTR(current_directory.as_ptr()),
            startup_ptr,
            &raw mut process,
        )
    }
    .map_err(|error| win32_error("creating suspended managed process", &error))?;
    if process.hProcess.is_invalid() || process.hThread.is_invalid() {
        if !process.hProcess.is_invalid() {
            // SAFETY: CreateProcessW returned this process handle but an invalid companion handle.
            let _ = unsafe { TerminateProcess(process.hProcess, MANAGED_TERMINATION_EXIT_CODE) };
            // SAFETY: the raw process handle has not been transferred to an owner.
            let _ = unsafe { CloseHandle(process.hProcess) };
        }
        if !process.hThread.is_invalid() {
            // SAFETY: the raw thread handle has not been transferred to an owner.
            let _ = unsafe { CloseHandle(process.hThread) };
        }
        return Err(PlatformError::Windows(
            "CreateProcessW returned incomplete process handles".to_owned(),
        ));
    }
    let primary_process = OwnedWin32Handle(process.hProcess.0 as isize);
    let primary_thread = OwnedWin32Handle(process.hThread.0 as isize);
    Ok((primary_process, primary_thread, process.dwProcessId))
}

pub(super) fn assign_and_resume(
    job: &OwnedWin32Handle,
    process: &OwnedWin32Handle,
    thread: &OwnedWin32Handle,
) -> PlatformResult<()> {
    // SAFETY: the job and process handles are valid and live.
    unsafe { AssignProcessToJobObject(job.raw(), process.raw()) }
        .map_err(|error| win32_error("assigning suspended process to job", &error))?;
    // SAFETY: the handle owns the primary thread, which CreateProcessW created suspended.
    let previous_suspend_count = unsafe { ResumeThread(thread.raw()) };
    if previous_suspend_count == u32::MAX {
        return Err(win32_last_error("resuming managed primary thread"));
    }
    if previous_suspend_count != 1 {
        return Err(PlatformError::Windows(format!(
            "managed primary thread had unexpected suspend count {previous_suspend_count}"
        )));
    }
    Ok(())
}

pub(super) fn duplicate_handle(source: &OwnedWin32Handle) -> PlatformResult<OwnedWin32Handle> {
    duplicate_raw_handle(source.raw(), false)
}

fn duplicate_raw_handle(source: HANDLE, inherit: bool) -> PlatformResult<OwnedWin32Handle> {
    let mut duplicate = HANDLE::default();
    let current = unsafe { GetCurrentProcess() };
    // SAFETY: source is live; destination points to a valid HANDLE output slot.
    unsafe {
        DuplicateHandle(
            current,
            source,
            current,
            &raw mut duplicate,
            0,
            inherit,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .map_err(|error| win32_error("duplicating managed process handle", &error))?;
    OwnedWin32Handle::new(duplicate, "duplicating managed process handle")
}

pub(super) fn terminate_job(job: &OwnedWin32Handle) -> PlatformResult<()> {
    // SAFETY: job is a valid owned Job Object handle.
    unsafe { TerminateJobObject(job.raw(), MANAGED_TERMINATION_EXIT_CODE) }
        .map_err(|error| win32_error("terminating managed process tree", &error))
}

pub(super) fn terminate_process(process: &OwnedWin32Handle) -> PlatformResult<()> {
    // SAFETY: process is a valid owned process handle.
    unsafe { TerminateProcess(process.raw(), MANAGED_TERMINATION_EXIT_CODE) }
        .map_err(|error| win32_error("terminating unassigned managed process", &error))
}

pub(super) fn terminate_process_if_running(process: &OwnedWin32Handle) -> PlatformResult<()> {
    if matches!(wait_for_handle(process, 0)?, HandleWait::Signalled) {
        return Ok(());
    }
    terminate_process(process)
}

pub(super) enum HandleWait {
    Signalled,
    TimedOut,
}

pub(super) fn wait_for_handle(
    handle: &OwnedWin32Handle,
    timeout_ms: u32,
) -> PlatformResult<HandleWait> {
    // SAFETY: handle is live and has synchronization rights from CreateProcessW.
    match unsafe { WaitForSingleObject(handle.raw(), timeout_ms) } {
        WAIT_OBJECT_0 => Ok(HandleWait::Signalled),
        WAIT_TIMEOUT => Ok(HandleWait::TimedOut),
        _ => Err(win32_last_error("waiting for managed primary process")),
    }
}

pub(super) fn process_exit_code(process: &OwnedWin32Handle) -> PlatformResult<u32> {
    let mut exit_code = 0;
    // SAFETY: process is a live process handle and the output pointer is valid.
    unsafe { GetExitCodeProcess(process.raw(), &raw mut exit_code) }
        .map_err(|error| win32_error("reading managed primary process exit code", &error))?;
    Ok(exit_code)
}

pub(super) fn win32_error(operation: &str, error: &windows::core::Error) -> PlatformError {
    PlatformError::Windows(format!("{operation}: {error}"))
}

fn win32_last_error(operation: &str) -> PlatformError {
    win32_error(operation, &windows::core::Error::from_thread())
}
