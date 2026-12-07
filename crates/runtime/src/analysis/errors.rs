use vibe_cs_demo::DemoError;
use vibe_cs_domain::DomainError;

pub(super) fn storage_error(error: vibe_cs_storage::StorageError) -> DomainError {
    match error {
        vibe_cs_storage::StorageError::Domain(error) => error,
        error => DomainError::Internal(error.to_string()),
    }
}

pub(crate) fn map_demo_error(error: DemoError) -> DomainError {
    match error {
        error @ DemoError::NotFound(_) => DomainError::NotFound(error.to_string()),
        error @ (DemoError::NotAFile(_)
        | DemoError::UnsupportedExtension(_)
        | DemoError::TooSmall { .. }
        | DemoError::TooLarge { .. }
        | DemoError::InvalidMagic
        | DemoError::EventLimitExceeded { .. }
        | DemoError::ParserResourceLimit { .. }
        | DemoError::UnsafeArchivePath(_)
        | DemoError::ArchiveEntryLimit(_)
        | DemoError::ArchiveSizeLimit(_)
        | DemoError::ArchiveDemoLimit(_)
        | DemoError::DuplicateArchivePath(_)
        | DemoError::UnsafeArchiveFileType(_)
        | DemoError::ArchiveCompressionRatio(_)
        | DemoError::EmptyDemoArchive
        | DemoError::MetadataUnavailable(_)
        | DemoError::Parse(_)) => DomainError::InvalidInput(error.to_string()),
        DemoError::Cancelled => DomainError::Conflict("demo analysis was cancelled".to_owned()),
        DemoError::Unavailable { capability, reason } => {
            DomainError::DependencyUnavailable(format!("{capability}: {reason}"))
        }
        error @ (DemoError::ParserPanicked
        | DemoError::Join(_)
        | DemoError::Io { .. }
        | DemoError::Zip(_)
        | DemoError::Walk(_)) => DomainError::Internal(error.to_string()),
    }
}
