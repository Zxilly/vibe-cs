use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use crate::{PlatformError, PlatformResult};

const MAXIMUM_PROCESS_TREE_ARGUMENTS: usize = 256;
const MAXIMUM_ENVIRONMENT_OVERRIDES: usize = 64;
pub(super) const MAXIMUM_WINDOWS_STRING_UTF16: usize = 32_767;
const BASELINE_ENVIRONMENT_NAMES: [&str; 33] = [
    "ALLUSERSPROFILE",
    "APPDATA",
    "COMMONPROGRAMFILES",
    "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432",
    "COMPUTERNAME",
    "COMSPEC",
    "DRIVERDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "LOGONSERVER",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "PROCESSOR_LEVEL",
    "PROCESSOR_REVISION",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "PUBLIC",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERDOMAIN",
    "USERDOMAIN_ROAMINGPROFILE",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

/// A direct, shell-free process launch whose descendants are owned as one tree.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessTreeSpec {
    pub(super) program: PathBuf,
    pub(super) args: Vec<OsString>,
    pub(super) current_dir: PathBuf,
    pub(super) environment_overrides: BTreeMap<String, OsString>,
    pub(super) track_direct_child: bool,
}

impl std::fmt::Debug for ProcessTreeSpec {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProcessTreeSpec")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("current_dir", &self.current_dir)
            .field(
                "environment_override_names",
                &self.environment_overrides.keys().collect::<Vec<_>>(),
            )
            .field("track_direct_child", &self.track_direct_child)
            .finish()
    }
}

impl ProcessTreeSpec {
    /// Creates a managed process-tree specification whose working directory is
    /// the canonical executable directory, never the caller's ambient directory.
    ///
    /// # Errors
    ///
    /// Rejects a program that is not an existing absolute file.
    pub fn new(program: impl Into<PathBuf>) -> PlatformResult<Self> {
        let program = program.into();
        let program = canonical_existing_file(&program, "process-tree program")?;
        let current_dir = program.parent().ok_or_else(|| {
            PlatformError::InvalidInput(
                "process-tree program must have an absolute parent directory".to_owned(),
            )
        })?;
        Ok(Self {
            current_dir: current_dir.to_path_buf(),
            program,
            args: Vec::new(),
            environment_overrides: BTreeMap::new(),
            track_direct_child: false,
        })
    }

    /// Launches the primary process outside the owned Job Object, then
    /// identity-checks and retains a termination handle for one exact-path
    /// direct child. The child is deliberately not assigned to the Job Object:
    /// injected games such as CS2 rely on their native process context while
    /// initializing NVIDIA's NVAPI extensions.
    #[must_use]
    pub fn track_direct_child(mut self) -> Self {
        self.track_direct_child = true;
        self
    }

    /// Adds one literal argv element; no command interpreter is involved.
    ///
    /// # Errors
    ///
    /// Rejects control characters or more than 256 arguments.
    pub fn arg(mut self, argument: impl Into<OsString>) -> PlatformResult<Self> {
        if self.args.len() >= MAXIMUM_PROCESS_TREE_ARGUMENTS {
            return Err(PlatformError::InvalidInput(format!(
                "process tree accepts at most {MAXIMUM_PROCESS_TREE_ARGUMENTS} arguments"
            )));
        }
        let argument = argument.into();
        validate_windows_string(&argument, "process-tree argument", true)?;
        self.args.push(argument);
        Ok(self)
    }

    /// Sets an existing absolute working directory.
    ///
    /// # Errors
    ///
    /// Rejects missing, relative, or non-directory paths.
    pub fn current_dir(mut self, directory: impl Into<PathBuf>) -> PlatformResult<Self> {
        let directory = directory.into();
        if !directory.is_absolute() || !directory.is_dir() {
            return Err(PlatformError::InvalidInput(
                "process-tree working directory must be an existing absolute directory".to_owned(),
            ));
        }
        let directory = dunce::canonicalize(&directory).map_err(|error| {
            PlatformError::InvalidInput(format!(
                "process-tree working directory could not be canonicalized: {error}"
            ))
        })?;
        validate_windows_string(
            directory.as_os_str(),
            "process-tree working directory",
            false,
        )?;
        self.current_dir = directory;
        Ok(self)
    }

    /// Adds or replaces one explicit environment value.
    ///
    /// The child receives only a fixed Windows baseline plus overrides declared
    /// through this method; unrelated parent variables are not inherited.
    ///
    /// # Errors
    ///
    /// Rejects unsafe names/values or more than 64 explicit overrides.
    pub fn environment_override(
        mut self,
        name: impl Into<String>,
        value: impl Into<OsString>,
    ) -> PlatformResult<Self> {
        let name = name.into();
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            || name.as_bytes()[0].is_ascii_digit()
        {
            return Err(PlatformError::InvalidInput(
                "environment override name must be an ASCII identifier".to_owned(),
            ));
        }
        let normalized_name = name.to_ascii_uppercase();
        if BASELINE_ENVIRONMENT_NAMES.contains(&normalized_name.as_str()) {
            return Err(PlatformError::InvalidInput(format!(
                "environment override {normalized_name} is reserved by the Windows baseline"
            )));
        }
        if !self.environment_overrides.contains_key(&normalized_name)
            && self.environment_overrides.len() >= MAXIMUM_ENVIRONMENT_OVERRIDES
        {
            return Err(PlatformError::InvalidInput(format!(
                "process tree accepts at most {MAXIMUM_ENVIRONMENT_OVERRIDES} environment overrides"
            )));
        }
        let value = value.into();
        validate_windows_string(&value, "environment override value", true)?;
        self.environment_overrides.insert(normalized_name, value);
        Ok(self)
    }

    /// Adds an environment override whose value is an existing absolute directory.
    ///
    /// # Errors
    ///
    /// Rejects invalid names and paths that are absent, relative, or not directories.
    pub fn environment_path_override(
        self,
        name: impl Into<String>,
        directory: impl Into<PathBuf>,
    ) -> PlatformResult<Self> {
        let directory = directory.into();
        if !directory.is_absolute() || !directory.is_dir() {
            return Err(PlatformError::InvalidInput(
                "environment path override must be an existing absolute directory".to_owned(),
            ));
        }
        let directory = dunce::canonicalize(directory).map_err(|error| {
            PlatformError::InvalidInput(format!(
                "environment path override could not be canonicalized: {error}"
            ))
        })?;
        self.environment_override(name, directory.into_os_string())
    }
}

pub(super) fn canonical_existing_file(path: &Path, label: &str) -> PlatformResult<PathBuf> {
    if !path.is_absolute() || !path.is_file() {
        return Err(PlatformError::InvalidInput(format!(
            "{label} must be an existing absolute file"
        )));
    }
    let canonical = dunce::canonicalize(path).map_err(|error| {
        PlatformError::InvalidInput(format!("{label} could not be canonicalized: {error}"))
    })?;
    if !canonical.is_file() {
        return Err(PlatformError::InvalidInput(format!(
            "{label} must resolve to a regular file"
        )));
    }
    validate_windows_string(canonical.as_os_str(), label, false)?;
    Ok(canonical)
}

pub(super) fn validate_windows_string(
    value: &OsStr,
    label: &str,
    allow_empty: bool,
) -> PlatformResult<()> {
    let value = value.to_str().ok_or_else(|| {
        PlatformError::InvalidInput(format!("{label} must contain valid Unicode"))
    })?;
    if (!allow_empty && value.is_empty()) || value.contains(['\0', '\r', '\n']) {
        return Err(PlatformError::InvalidInput(format!(
            "{label} is empty or contains control characters"
        )));
    }
    if value.encode_utf16().count() >= MAXIMUM_WINDOWS_STRING_UTF16 {
        return Err(PlatformError::InvalidInput(format!(
            "{label} exceeds the Windows UTF-16 limit"
        )));
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn quote_windows_argument(argument: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let argument = argument.encode_wide().collect::<Vec<_>>();
    if !argument.is_empty()
        && !argument.iter().any(|unit| {
            *unit == u16::from(b' ') || *unit == u16::from(b'\t') || *unit == u16::from(b'"')
        })
    {
        return argument;
    }

    let mut quoted = Vec::with_capacity(argument.len().saturating_add(2));
    quoted.push(u16::from(b'"'));
    let mut backslashes = 0usize;
    for unit in argument {
        if unit == u16::from(b'\\') {
            backslashes = backslashes.saturating_add(1);
            continue;
        }
        if unit == u16::from(b'"') {
            quoted.extend(std::iter::repeat_n(
                u16::from(b'\\'),
                backslashes.saturating_mul(2).saturating_add(1),
            ));
        } else {
            quoted.extend(std::iter::repeat_n(u16::from(b'\\'), backslashes));
        }
        backslashes = 0;
        quoted.push(unit);
    }
    quoted.extend(std::iter::repeat_n(
        u16::from(b'\\'),
        backslashes.saturating_mul(2),
    ));
    quoted.push(u16::from(b'"'));
    quoted
}

#[cfg(windows)]
pub(super) fn build_environment_block(spec: &ProcessTreeSpec) -> PlatformResult<Vec<u16>> {
    let mut values = BTreeMap::<String, OsString>::new();
    for name in BASELINE_ENVIRONMENT_NAMES {
        if let Some(value) = std::env::var_os(name) {
            validate_windows_string(&value, "baseline environment value", true)?;
            values.insert(name.to_owned(), value);
        }
    }
    values.extend(spec.environment_overrides.clone());
    let mut block = Vec::new();
    for (name, value) in values {
        let entry = OsString::from(format!("{name}={}", value.to_string_lossy()));
        block.extend(wide_nul(&entry));
    }
    block.push(0);
    if block.len() > MAXIMUM_WINDOWS_STRING_UTF16 {
        return Err(PlatformError::InvalidInput(
            "managed process environment exceeds the Windows UTF-16 limit".to_owned(),
        ));
    }
    Ok(block)
}

#[cfg(windows)]
pub(super) fn wide_nul(value: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(std::iter::once(0)).collect()
}
