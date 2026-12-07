use axum::http::{HeaderMap, Method, Uri, header, request::Builder};

use super::{COMMAND_NAMESPACE, DesktopCommandError, UPLOAD_BOUNDARY};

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
        ["recorded-clips", id, "stream"]
        | ["media", "assets", id, "stream" | "thumbnail"]
        | ["editor", "packages", id, "download"]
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

pub(super) fn validate_upload_path(path: &str) -> Result<(), DesktopCommandError> {
    validate_desktop_path(path)?;
    let is_allowed = matches!(path, "/media/assets" | "/editor/packages/upload")
        || path
            .strip_prefix("/media/assets/")
            .and_then(|tail| tail.strip_suffix("/replace"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/'));
    if !is_allowed {
        return Err(DesktopCommandError::invalid(
            "desktop upload target is not allowed",
        ));
    }
    Ok(())
}

pub(super) fn multipart_body(file_name: &str, project_id: Option<&str>, bytes: &[u8]) -> Vec<u8> {
    let safe_name = file_name.replace(['\r', '\n', '"'], "_");
    let mut body = Vec::with_capacity(bytes.len().saturating_add(512));
    if let Some(project_id) = project_id {
        body.extend_from_slice(format!("--{UPLOAD_BOUNDARY}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Disposition: form-data; name=\"project_id\"\r\n\r\n");
        body.extend_from_slice(project_id.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{UPLOAD_BOUNDARY}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"files\"; filename=\"{safe_name}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{UPLOAD_BOUNDARY}--\r\n").as_bytes());
    body
}

pub(super) fn decode_hex(value: &str) -> Result<String, DesktopCommandError> {
    if !value.len().is_multiple_of(2) || value.len() > 2048 {
        return Err(DesktopCommandError::invalid("invalid upload file name"));
    }
    let bytes = value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let pair = std::str::from_utf8(pair)
                .map_err(|_| DesktopCommandError::invalid("invalid upload file name"))?;
            u8::from_str_radix(pair, 16)
                .map_err(|_| DesktopCommandError::invalid("invalid upload file name"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    String::from_utf8(bytes)
        .map_err(|_| DesktopCommandError::invalid("invalid upload file name encoding"))
}
