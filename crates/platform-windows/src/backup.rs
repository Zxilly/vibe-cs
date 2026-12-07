use std::{fs, path::PathBuf};

use uuid::Uuid;

use crate::{
    PlatformError, PlatformResult,
    fs_atomic::{atomic_write, atomic_write_new, remove_file_synced, write_new_synced},
    io_error,
};

mod journal;
#[cfg(test)]
mod tests;

use self::journal::{
    JOURNAL_FILE_NAME, Journal, JournalEntry, OriginalState, RestoreAction, RestoreOperation,
    backup_name, backup_state, load_journal, optional_file_hash, read_bounded_file, sha256,
    target_state, validate_absolute_path, validate_managed_files, verify_restored,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedFile {
    pub target: PathBuf,
    pub replacement_sha256: String,
}

impl ManagedFile {
    #[must_use]
    pub fn for_bytes(target: impl Into<PathBuf>, replacement: &[u8]) -> Self {
        Self {
            target: target.into(),
            replacement_sha256: sha256(replacement),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryStatus {
    Clean,
    Pending {
        transaction_id: Uuid,
        restorable: bool,
        files: Vec<FileRecoveryStatus>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecoveryStatus {
    pub target: PathBuf,
    pub backup: BackupState,
    pub target_state: TargetState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupState {
    NotRequired,
    Verified,
    Missing,
    Tampered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetState {
    Original,
    Managed,
    Missing,
    Diverged,
}

#[derive(Debug, Clone)]
pub struct BackupManager {
    recovery_dir: PathBuf,
    maximum_file_bytes: u64,
}

impl BackupManager {
    /// Creates a manager whose journal and immutable backups live in one directory.
    ///
    /// # Errors
    ///
    /// Rejects relative paths and files in place of the recovery directory.
    pub fn new(recovery_dir: impl Into<PathBuf>) -> PlatformResult<Self> {
        Self::with_maximum_file_bytes(recovery_dir, 1024 * 1024)
    }

    /// Creates a manager with an explicit per-file read and backup limit.
    ///
    /// # Errors
    ///
    /// Rejects invalid directories and a zero byte limit.
    pub fn with_maximum_file_bytes(
        recovery_dir: impl Into<PathBuf>,
        maximum_file_bytes: u64,
    ) -> PlatformResult<Self> {
        let recovery_dir = recovery_dir.into();
        validate_absolute_path(&recovery_dir)?;
        if maximum_file_bytes == 0 {
            return Err(PlatformError::InvalidInput(
                "maximum backup file size must be positive".to_owned(),
            ));
        }
        fs::create_dir_all(&recovery_dir)
            .map_err(|error| io_error("creating recovery directory", &recovery_dir, error))?;
        if !recovery_dir.is_dir() {
            return Err(PlatformError::InvalidInput(
                "recovery path must be a directory".to_owned(),
            ));
        }
        Ok(Self {
            recovery_dir,
            maximum_file_bytes,
        })
    }

    #[must_use]
    pub fn journal_path(&self) -> PathBuf {
        self.recovery_dir.join(JOURNAL_FILE_NAME)
    }

    /// Snapshots every existing target and atomically publishes one journal.
    ///
    /// Call this before writing managed contents. Existing backups are never
    /// overwritten, and a pending transaction must be recovered first.
    ///
    /// # Errors
    ///
    /// Returns an integrity or I/O error without modifying any target file.
    pub fn prepare(&self, managed: &[ManagedFile]) -> PlatformResult<Uuid> {
        if self
            .journal_path()
            .try_exists()
            .map_err(|error| io_error("checking recovery journal", self.journal_path(), error))?
        {
            return Err(PlatformError::RecoveryPending);
        }
        validate_managed_files(managed)?;

        let transaction_id = Uuid::new_v4();
        let mut entries = Vec::with_capacity(managed.len());
        let mut created_backups = Vec::new();
        let result = (|| {
            for (index, file) in managed.iter().enumerate() {
                let backup_name = backup_name(index, &file.target);
                let backup_path = self.recovery_dir.join(&backup_name);
                let original = if file
                    .target
                    .try_exists()
                    .map_err(|error| io_error("checking managed file", &file.target, error))?
                {
                    let bytes = read_bounded_file(&file.target, self.maximum_file_bytes)?;
                    let original_sha256 = sha256(&bytes);
                    write_new_synced(&backup_path, &bytes).map_err(|error| {
                        PlatformError::BackupIntegrity {
                            path: backup_path.clone(),
                            reason: format!("refusing to replace an existing backup: {error}"),
                        }
                    })?;
                    created_backups.push(backup_path.clone());
                    let verified = read_bounded_file(&backup_path, self.maximum_file_bytes)?;
                    if sha256(&verified) != original_sha256 {
                        return Err(PlatformError::BackupIntegrity {
                            path: backup_path,
                            reason: "backup hash changed immediately after synchronization"
                                .to_owned(),
                        });
                    }
                    OriginalState::Present {
                        sha256: original_sha256,
                        size: u64::try_from(bytes.len()).map_err(|_| {
                            PlatformError::InvalidInput("managed file is too large".to_owned())
                        })?,
                        backup_name: Some(backup_name),
                    }
                } else {
                    OriginalState::Absent
                };
                entries.push(JournalEntry {
                    target: file.target.clone(),
                    replacement_sha256: file.replacement_sha256.clone(),
                    original,
                });
            }
            let journal = Journal {
                transaction_id,
                entries,
            };
            let bytes = serde_json::to_vec_pretty(&journal)?;
            atomic_write_new(&self.journal_path(), &bytes)?;
            Ok(transaction_id)
        })();
        if result.is_err() {
            for backup in created_backups {
                let _ = fs::remove_file(backup);
            }
        }
        result
    }

    /// Inspects a pending transaction without mutating managed files.
    ///
    /// # Errors
    ///
    /// Returns an error when the journal itself is invalid or unreadable.
    pub fn status(&self) -> PlatformResult<RecoveryStatus> {
        let Some(journal) = load_journal(&self.journal_path())? else {
            return Ok(RecoveryStatus::Clean);
        };
        let mut files = Vec::with_capacity(journal.entries.len());
        let mut restorable = true;
        for (index, entry) in journal.entries.iter().enumerate() {
            let backup = backup_state(&self.recovery_dir, self.maximum_file_bytes, index, entry);
            let target_state = target_state(entry, self.maximum_file_bytes)?;
            let target_is_safe = match &entry.original {
                OriginalState::Present { .. } => matches!(
                    target_state,
                    TargetState::Original | TargetState::Managed | TargetState::Missing
                ),
                OriginalState::Absent => {
                    matches!(target_state, TargetState::Managed | TargetState::Missing)
                }
            };
            restorable &=
                !matches!(backup, BackupState::Missing | BackupState::Tampered) && target_is_safe;
            files.push(FileRecoveryStatus {
                target: entry.target.clone(),
                backup,
                target_state,
            });
        }
        Ok(RecoveryStatus::Pending {
            transaction_id: journal.transaction_id,
            restorable,
            files,
        })
    }

    /// Restores all targets only after every backup and current target passes
    /// a full preflight. A third-party edit aborts the entire recovery.
    ///
    /// # Errors
    ///
    /// Returns an integrity or conflict error before changing any target.
    pub fn restore(&self) -> PlatformResult<()> {
        let journal =
            load_journal(&self.journal_path())?.ok_or(PlatformError::RecoveryNotPending)?;
        let mut actions = Vec::with_capacity(journal.entries.len());
        for (index, entry) in journal.entries.iter().enumerate() {
            let observed = optional_file_hash(&entry.target, self.maximum_file_bytes)?;
            match &entry.original {
                OriginalState::Present {
                    sha256: original_sha256,
                    size,
                    backup_name: Some(recorded_name),
                } => {
                    let expected_name = backup_name(index, &entry.target);
                    if recorded_name != &expected_name {
                        return Err(PlatformError::BackupIntegrity {
                            path: self.recovery_dir.join(recorded_name),
                            reason: "journal backup name does not match its target".to_owned(),
                        });
                    }
                    let backup_path = self.recovery_dir.join(&expected_name);
                    let bytes = read_bounded_file(&backup_path, self.maximum_file_bytes)?;
                    if u64::try_from(bytes.len()).ok() != Some(*size)
                        || sha256(&bytes) != *original_sha256
                    {
                        return Err(PlatformError::BackupIntegrity {
                            path: backup_path,
                            reason: "backup size or SHA-256 does not match the journal".to_owned(),
                        });
                    }
                    if observed.as_deref().is_some_and(|hash| {
                        hash != original_sha256 && hash != entry.replacement_sha256
                    }) {
                        return Err(PlatformError::RecoveryConflict {
                            path: entry.target.clone(),
                            reason: "target contains data not owned by this transaction".to_owned(),
                        });
                    }
                    let already_original = observed.as_deref() == Some(original_sha256.as_str());
                    actions.push(RestoreAction {
                        target: entry.target.clone(),
                        observed,
                        operation: if already_original {
                            RestoreOperation::None
                        } else {
                            RestoreOperation::Write(bytes)
                        },
                    });
                }
                OriginalState::Absent => {
                    if observed
                        .as_deref()
                        .is_some_and(|hash| hash != entry.replacement_sha256)
                    {
                        return Err(PlatformError::RecoveryConflict {
                            path: entry.target.clone(),
                            reason: "target contains data not owned by this transaction".to_owned(),
                        });
                    }
                    actions.push(RestoreAction {
                        target: entry.target.clone(),
                        operation: if observed.is_some() {
                            RestoreOperation::Remove
                        } else {
                            RestoreOperation::None
                        },
                        observed,
                    });
                }
                OriginalState::Present {
                    backup_name: None, ..
                } => {
                    return Err(PlatformError::BackupIntegrity {
                        path: self.journal_path(),
                        reason: "journal omits the backup for an existing target".to_owned(),
                    });
                }
            }
        }

        // Recheck every target before the first mutation so a stale preflight
        // cannot silently overwrite a file changed by another process.
        for action in &actions {
            let current = optional_file_hash(&action.target, self.maximum_file_bytes)?;
            if current != action.observed {
                return Err(PlatformError::RecoveryConflict {
                    path: action.target.clone(),
                    reason: "target changed during recovery preflight".to_owned(),
                });
            }
        }
        for action in actions {
            match action.operation {
                RestoreOperation::None => {}
                RestoreOperation::Write(bytes) => atomic_write(&action.target, &bytes)?,
                RestoreOperation::Remove => remove_file_synced(&action.target)?,
            }
        }
        verify_restored(&journal, self.maximum_file_bytes)?;

        // Removing the journal commits recovery. Backup cleanup afterward is
        // best-effort: an orphan is safe, while a journal without its backup is not.
        remove_file_synced(&self.journal_path())?;
        for (index, entry) in journal.entries.iter().enumerate() {
            if matches!(entry.original, OriginalState::Present { .. }) {
                let _ = fs::remove_file(self.recovery_dir.join(backup_name(index, &entry.target)));
            }
        }
        Ok(())
    }
}
