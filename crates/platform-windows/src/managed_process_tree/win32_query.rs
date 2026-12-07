use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Mutex,
};

use windows::{
    Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            JobObjects::{
                JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList,
                QueryInformationJobObject,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW,
            },
        },
    },
    core::{Error, HRESULT, PWSTR},
};

use super::win32_process::{OwnedWin32Handle, terminate_process_if_running, win32_error};
use crate::{PlatformError, PlatformResult};

const MAXIMUM_JOB_MEMBERS: usize = 256;

pub(super) fn query_direct_child_process_ids(parent_process_id: u32) -> PlatformResult<Vec<u32>> {
    // SAFETY: the returned snapshot is a newly owned kernel handle.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|error| win32_error("creating managed child process snapshot", &error))?;
    let snapshot = OwnedWin32Handle::new(snapshot, "creating managed child process snapshot")?;
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).map_err(|_| {
            PlatformError::Windows("PROCESSENTRY32W size did not fit u32".to_owned())
        })?,
        ..Default::default()
    };
    // SAFETY: `entry` is correctly sized and writable for the snapshot enumeration.
    let mut current = unsafe { Process32FirstW(snapshot.raw(), &raw mut entry) };
    let mut children = Vec::new();
    loop {
        match current {
            Ok(()) => {
                if entry.th32ProcessID != 0 && entry.th32ParentProcessID == parent_process_id {
                    children.push(entry.th32ProcessID);
                }
                // SAFETY: snapshot and entry remain valid and exclusive.
                current = unsafe { Process32NextW(snapshot.raw(), &raw mut entry) };
            }
            Err(error) if is_no_more_files(&error) => break,
            Err(error) => {
                return Err(win32_error(
                    "enumerating managed child process snapshot",
                    &error,
                ));
            }
        }
    }
    Ok(children)
}

pub(super) fn open_tracked_direct_child(
    process_id: u32,
    expected_executable: &Path,
) -> PlatformResult<OwnedWin32Handle> {
    // SAFETY: the identity-matched PID is opened only with the rights required
    // to query, wait, and terminate it during cancellation or shutdown.
    let process = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
            false,
            process_id,
        )
    }
    .map_err(|error| win32_error("opening tracked direct child", &error))?;
    let process = OwnedWin32Handle::new(process, "opening tracked direct child")?;
    let actual_executable = query_process_image_from_handle(&process).ok_or_else(|| {
        PlatformError::Windows("querying tracked direct-child image failed".to_owned())
    })?;
    if !same_file::is_same_file(&actual_executable, expected_executable).unwrap_or(false) {
        return Err(PlatformError::InvalidInput(format!(
            "tracked direct child changed identity from {} to {}",
            expected_executable.display(),
            actual_executable.display()
        )));
    }
    Ok(process)
}

pub(super) fn terminate_tracked_process(
    tracked: &Mutex<Option<OwnedWin32Handle>>,
) -> PlatformResult<()> {
    let tracked = tracked.lock().map_err(|_| {
        PlatformError::Windows("tracked direct-child process lock was poisoned".to_owned())
    })?;
    tracked
        .as_ref()
        .map_or(Ok(()), terminate_process_if_running)
}

fn is_no_more_files(error: &Error) -> bool {
    error.code() == HRESULT::from_win32(ERROR_NO_MORE_FILES.0)
}

pub(super) fn query_job_process_ids(job: &OwnedWin32Handle) -> PlatformResult<Vec<u32>> {
    #[repr(C)]
    struct ProcessIdBuffer {
        header: JOBOBJECT_BASIC_PROCESS_ID_LIST,
        additional_ids: [usize; MAXIMUM_JOB_MEMBERS - 1],
    }
    let mut buffer = ProcessIdBuffer {
        header: JOBOBJECT_BASIC_PROCESS_ID_LIST::default(),
        additional_ids: [0; MAXIMUM_JOB_MEMBERS - 1],
    };
    let size = u32::try_from(std::mem::size_of::<ProcessIdBuffer>()).map_err(|_| {
        PlatformError::Windows("job process list buffer size did not fit u32".to_owned())
    })?;
    // SAFETY: the output pointer refers to a buffer whose layout starts with the documented
    // variable-sized JOBOBJECT_BASIC_PROCESS_ID_LIST header and has capacity for 256 IDs.
    let query = unsafe {
        QueryInformationJobObject(
            Some(job.raw()),
            JobObjectBasicProcessIdList,
            (&raw mut buffer).cast(),
            size,
            None,
        )
    };
    let assigned = usize::try_from(buffer.header.NumberOfAssignedProcesses).map_err(|_| {
        PlatformError::Windows("managed job process count did not fit usize".to_owned())
    })?;
    let listed = usize::try_from(buffer.header.NumberOfProcessIdsInList).map_err(|_| {
        PlatformError::Windows("managed job listed process count did not fit usize".to_owned())
    })?;
    if assigned > MAXIMUM_JOB_MEMBERS {
        return Err(PlatformError::Windows(format!(
            "managed job contains {assigned} processes; maximum supported is {MAXIMUM_JOB_MEMBERS}"
        )));
    }
    query.map_err(|error| win32_error("querying managed job process members", &error))?;
    if assigned != listed {
        return Err(PlatformError::Windows(format!(
            "managed job membership changed during its bounded query ({assigned} assigned, {listed} listed)"
        )));
    }
    // SAFETY: QueryInformationJobObject reported `listed <= MAXIMUM_JOB_MEMBERS`; the header's
    // trailing one-element array is followed immediately by `additional_ids` in this repr(C) buffer.
    let raw_ids =
        unsafe { std::slice::from_raw_parts(buffer.header.ProcessIdList.as_ptr(), listed) };
    raw_ids
        .iter()
        .map(|value| {
            u32::try_from(*value).map_err(|_| {
                PlatformError::Windows("managed process ID did not fit u32".to_owned())
            })
        })
        .collect()
}

pub(super) fn query_process_image(process_id: u32) -> Option<PathBuf> {
    let handle =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let handle = OwnedWin32Handle::new(handle, "opening managed job member").ok()?;
    query_process_image_from_handle(&handle)
}

fn query_process_image_from_handle(handle: &OwnedWin32Handle) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;

    let mut buffer = vec![0u16; 32_768];
    let mut length = u32::try_from(buffer.len()).ok()?;
    // SAFETY: the process handle and writable UTF-16 output buffer are valid.
    unsafe {
        QueryFullProcessImageNameW(
            handle.raw(),
            PROCESS_NAME_FORMAT::default(),
            PWSTR(buffer.as_mut_ptr()),
            &raw mut length,
        )
    }
    .ok()?;
    buffer.truncate(usize::try_from(length).ok()?);
    Some(PathBuf::from(OsString::from_wide(&buffer)))
}
