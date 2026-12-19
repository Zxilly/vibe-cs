use axum::http::{HeaderMap, Method, Uri, header, request::Builder};

use super::{COMMAND_NAMESPACE, DesktopCommandError};

pub(super) fn copy_request_header(
    builder: &mut Builder,
    headers: &HeaderMap,
    name: header::HeaderName,
) {
    if let Some(value) = headers.get(&name) {
        *builder = std::mem::take(builder).header(name, value);
    }
}

pub(super) fn media_uri(uri: &Uri) -> Result<Uri, DesktopCommandError> {
    validate_media_path(uri.path())?;
    let path_and_query = uri
        .path_and_query()
        .map_or_else(|| uri.path(), axum::http::uri::PathAndQuery::as_str);
    internal_uri(path_and_query)
}

pub(super) fn validate_media_method(method: &Method) -> Result<(), DesktopCommandError> {
    if method == Method::GET || method == Method::HEAD {
        return Ok(());
    }
    Err(DesktopCommandError::invalid(
        "desktop media protocol is read-only",
    ))
}

fn validate_media_path(path: &str) -> Result<(), DesktopCommandError> {
    let segments = path
        .strip_prefix('/')
        .map(|path| path.split('/').collect::<Vec<_>>())
        .unwrap_or_default();
    let is_uuid = |value: &str| uuid::Uuid::parse_str(value).is_ok();
    let is_decimal =
        |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    let is_map_name = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    };
    let allowed = match segments.as_slice() {
        ["media", "assets", id, "stream" | "thumbnail"]
        | ["media", "assets", id, "proxy", "stream"] => is_uuid(id),
        // 「11 输出与任务记录」's 「播放」. The kind is one of the two the
        // outputs route knows, spelled out rather than matched loosely: this
        // list is what keeps the media protocol from becoming a way to read
        // arbitrary service paths.
        ["outputs", kind, id, "stream"] => matches!(*kind, "recording" | "export") && is_uuid(id),
        ["players", steam_id, "avatar"] => is_decimal(steam_id),
        [
            "cosmetics",
            "catalog",
            "items",
            item,
            "paint-kits",
            paint_kit,
            "image",
        ] => is_decimal(item) && is_decimal(paint_kit),
        ["maps", map_name, "radar"] => is_map_name(map_name),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(DesktopCommandError::invalid(
            "desktop media resource is not allowed",
        ))
    }
}

fn validate_desktop_path(path: &str) -> Result<(), DesktopCommandError> {
    if !path.starts_with('/')
        || path.starts_with(COMMAND_NAMESPACE)
        || path.contains("//")
        || path
            .chars()
            .any(|value| matches!(value, '\r' | '\n' | '\0'))
    {
        return Err(DesktopCommandError::invalid(
            "invalid desktop resource path",
        ));
    }
    Ok(())
}

pub(super) fn internal_uri(path: &str) -> Result<Uri, DesktopCommandError> {
    validate_desktop_path(path)?;
    format!("{}{}", COMMAND_NAMESPACE.trim_end_matches('/'), path)
        .parse()
        .map_err(|error| DesktopCommandError::invalid(format!("invalid resource URI: {error}")))
}
