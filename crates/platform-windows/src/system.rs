use crate::{PlatformError, PlatformResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub process_id: u32,
    pub executable_name: String,
}

/// Lists running processes whose executable name matches `executable_name` (case-insensitive).
///
/// # Errors
///
/// Returns [`PlatformError`] if `executable_name` is invalid or the Win32 snapshot fails.
#[cfg(windows)]
pub fn discover_processes(executable_name: &str) -> PlatformResult<Vec<ProcessInfo>> {
    windows_impl::discover_processes(executable_name)
}

/// Lists running processes whose executable name matches `executable_name` (case-insensitive).
///
/// # Errors
///
/// Always returns [`PlatformError::Unsupported`] on non-Windows targets.
#[cfg(not(windows))]
pub fn discover_processes(_executable_name: &str) -> PlatformResult<Vec<ProcessInfo>> {
    Err(PlatformError::Unsupported)
}

#[cfg(windows)]
mod windows_impl {
    use std::mem::size_of;

    use windows::{
        Win32::{
            Foundation::ERROR_NO_MORE_FILES,
            System::Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
        },
        core::{Error, HRESULT, Owned},
    };

    use super::{PlatformError, PlatformResult, ProcessInfo};

    pub(super) fn discover_processes(executable_name: &str) -> PlatformResult<Vec<ProcessInfo>> {
        validate_executable_name(executable_name)?;
        // SAFETY: the returned snapshot is a newly owned kernel handle.
        let raw_snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
            .map_err(|error| win32_error("creating process snapshot", &error))?;
        // SAFETY: `raw_snapshot` is uniquely owned by this call and is not a pseudo handle.
        let snapshot = unsafe { Owned::new(raw_snapshot) };
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).map_err(|_| {
                PlatformError::Windows("PROCESSENTRY32W size does not fit u32".to_owned())
            })?,
            ..Default::default()
        };
        // SAFETY: `entry` is correctly sized and writable for the duration of the call.
        let mut current = unsafe { Process32FirstW(*snapshot, &raw mut entry) };
        let mut processes = Vec::new();
        loop {
            match current {
                Ok(()) => {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|unit| *unit == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    if entry.th32ProcessID != 0 && name.eq_ignore_ascii_case(executable_name) {
                        processes.push(ProcessInfo {
                            process_id: entry.th32ProcessID,
                            executable_name: name,
                        });
                    }
                    // SAFETY: the snapshot and initialized entry remain valid and exclusive.
                    current = unsafe { Process32NextW(*snapshot, &raw mut entry) };
                }
                Err(error) if is_no_more_files(&error) => break,
                Err(error) => {
                    return Err(win32_error("enumerating process snapshot", &error));
                }
            }
        }
        Ok(processes)
    }

    fn validate_executable_name(name: &str) -> PlatformResult<()> {
        if name.is_empty()
            || name.len() > 260
            || name.chars().any(char::is_control)
            || name.contains(['/', '\\'])
        {
            return Err(PlatformError::InvalidInput(
                "executable name must be one bounded file name".to_owned(),
            ));
        }
        Ok(())
    }

    fn is_no_more_files(error: &Error) -> bool {
        error.code() == HRESULT::from_win32(ERROR_NO_MORE_FILES.0)
    }

    fn win32_error(operation: &str, error: &Error) -> PlatformError {
        PlatformError::Windows(format!(
            "{operation} failed (HRESULT {:#010x}): {error}",
            error.code().0.cast_unsigned()
        ))
    }
}
