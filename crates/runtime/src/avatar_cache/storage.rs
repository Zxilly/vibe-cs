use std::path::Path;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::{
    MAXIMUM_STEAM_AVATAR_BYTES, SteamAvatarImage, detect_steam_avatar_mime, is_steam_id,
};

pub(super) fn validate_image(image: &SteamAvatarImage) -> Result<(), DomainError> {
    if image.bytes.is_empty()
        || image.bytes.len() > MAXIMUM_STEAM_AVATAR_BYTES
        || detect_steam_avatar_mime(&image.bytes) != Some(image.mime_type)
        || mime_extension(image.mime_type).is_none()
    {
        return Err(DomainError::InvalidInput(
            "Steam avatar bytes or MIME type are invalid".to_owned(),
        ));
    }
    Ok(())
}

pub(super) async fn read_bounded(path: &Path) -> Result<Vec<u8>, DomainError> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|error| cache_io_error(&error))?;
    let limit = u64::try_from(MAXIMUM_STEAM_AVATAR_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| cache_io_error(&error))?;
    if bytes.len() > MAXIMUM_STEAM_AVATAR_BYTES {
        return Err(DomainError::InvalidInput(
            "cached Steam avatar exceeds the size limit".to_owned(),
        ));
    }
    Ok(bytes)
}

pub(super) async fn write_atomic(
    root: &Path,
    destination: &Path,
    steam_id: &str,
    bytes: &[u8],
) -> Result<(), DomainError> {
    let temporary = root.join(format!(".avatar-{steam_id}-{}.tmp", Uuid::new_v4()));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .await
        .map_err(|error| cache_io_error(&error))?;
    let result = async {
        file.write_all(bytes)
            .await
            .map_err(|error| cache_io_error(&error))?;
        file.flush().await.map_err(|error| cache_io_error(&error))?;
        file.sync_all()
            .await
            .map_err(|error| cache_io_error(&error))?;
        drop(file);
        tokio::fs::rename(&temporary, destination)
            .await
            .map_err(|error| cache_io_error(&error))
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    result
}

pub(super) fn entry_name(steam_id: &str, hash: &str, extension: &str) -> String {
    format!("{steam_id}-{hash}.{extension}")
}

pub(super) fn parse_entry_name(name: &str) -> Option<(String, String, &'static str)> {
    let (steam_id, file) = name.split_once('-')?;
    if !is_steam_id(steam_id) {
        return None;
    }
    let path = Path::new(file);
    let hash = path.file_stem()?.to_str()?;
    let extension = path.extension()?.to_str()?;
    let extension = if extension.eq_ignore_ascii_case("jpg") {
        "jpg"
    } else if extension.eq_ignore_ascii_case("png") {
        "png"
    } else if extension.eq_ignore_ascii_case("webp") {
        "webp"
    } else {
        return None;
    };
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| (steam_id.to_owned(), hash.to_ascii_lowercase(), extension))
}

pub(super) fn is_temporary_name(name: &str) -> bool {
    name.starts_with(".avatar-")
        && Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
        && name.len() <= 128
}

pub(super) fn mime_extension(mime_type: &str) -> Option<&'static str> {
    match mime_type {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

pub(super) fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

pub(super) fn cache_io_error(error: &std::io::Error) -> DomainError {
    DomainError::Internal(format!("avatar cache I/O failed: {error}"))
}
