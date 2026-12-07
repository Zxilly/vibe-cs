mod types;
mod validation;

#[cfg(test)]
mod tests;

use std::{fmt, sync::Arc};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, Response, header},
};
use serde_json::Value;
use tauri::State;
use tokio::sync::OnceCell;
use tower::ServiceExt;

pub(crate) use types::{DesktopCall, DesktopCommandError, DesktopMethod};

use validation::{
    copy_request_header, decode_hex, internal_uri, media_uri, multipart_body,
    validate_media_method, validate_upload_path,
};

const MAXIMUM_COMMAND_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
const MAXIMUM_BINARY_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
const MAXIMUM_MEDIA_RESPONSE_BYTES: usize = 256 * 1024 * 1024;
const COMMAND_NAMESPACE: &str = "/api/";
const UPLOAD_BOUNDARY: &str = "vibe-cs-tauri-upload";

#[derive(Clone)]
pub(crate) struct DesktopBridge {
    router: Arc<OnceCell<Router>>,
}

impl fmt::Debug for DesktopBridge {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DesktopBridge")
            .field("ready", &self.router.initialized())
            .finish()
    }
}

impl DesktopBridge {
    pub(crate) fn new(router: Arc<OnceCell<Router>>) -> Self {
        Self { router }
    }

    fn router(&self) -> Router {
        self.router
            .get()
            .expect("desktop router is initialized before the main window")
            .clone()
    }

    pub(crate) async fn dispatch(&self, call: DesktopCall) -> Result<Value, DesktopCommandError> {
        let router = self.router();
        let method = call.method.as_http_method();
        let uri = call.internal_uri()?;
        let body = call
            .body
            .map_or_else(|| Ok(Vec::new()), |body| serde_json::to_vec(&body))
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "tauri.localhost")
            .header(header::ORIGIN, "tauri://localhost");
        if !body.is_empty() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let response = router
            .oneshot(
                request
                    .body(Body::from(body))
                    .map_err(|error| DesktopCommandError::internal(error.to_string()))?,
            )
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAXIMUM_COMMAND_RESPONSE_BYTES)
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        if status.is_success() {
            if bytes.is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_slice(&bytes)
                .map_err(|error| DesktopCommandError::internal(error.to_string()));
        }
        let problem = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
        Err(DesktopCommandError::from_problem(status.as_u16(), &problem))
    }

    pub(crate) async fn dispatch_media(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        match self.try_dispatch_media(request).await {
            Ok(response) => response,
            Err(error) => error.into_response(),
        }
    }

    pub(crate) async fn dispatch_binary(&self, path: &str) -> Result<Vec<u8>, DesktopCommandError> {
        let uri = internal_uri(path)?;
        let router = self.router();
        let response = router
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(uri)
                    .header(header::HOST, "tauri.localhost")
                    .header(header::ORIGIN, "tauri://localhost")
                    .header(
                        header::ACCEPT,
                        "application/vnd.vibe-cs.replay, application/octet-stream",
                    )
                    .body(Body::empty())
                    .map_err(|error| DesktopCommandError::internal(error.to_string()))?,
            )
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAXIMUM_BINARY_RESPONSE_BYTES)
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        if !status.is_success() {
            let problem = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
            return Err(DesktopCommandError::from_problem(status.as_u16(), &problem));
        }
        // Takes over the body's buffer where it can instead of copying it.
        Ok(bytes.into())
    }

    async fn dispatch_upload(
        &self,
        path: &str,
        file_name: &str,
        project_id: Option<&str>,
        bytes: Vec<u8>,
    ) -> Result<Value, DesktopCommandError> {
        validate_upload_path(path)?;
        let uri = internal_uri(path)?;
        let router = self.router();
        let body = multipart_body(file_name, project_id, &bytes);
        let response = router
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(uri)
                    .header(header::HOST, "tauri.localhost")
                    .header(header::ORIGIN, "tauri://localhost")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={UPLOAD_BOUNDARY}"),
                    )
                    .body(Body::from(body))
                    .map_err(|error| DesktopCommandError::internal(error.to_string()))?,
            )
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAXIMUM_COMMAND_RESPONSE_BYTES)
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        if status.is_success() {
            return serde_json::from_slice(&bytes)
                .map_err(|error| DesktopCommandError::internal(error.to_string()));
        }
        let problem = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
        Err(DesktopCommandError::from_problem(status.as_u16(), &problem))
    }

    async fn try_dispatch_media(
        &self,
        request: Request<Vec<u8>>,
    ) -> Result<Response<Vec<u8>>, DesktopCommandError> {
        validate_media_method(request.method())?;
        let router = self.router();
        let uri = media_uri(request.uri())?;
        let (parts, body) = request.into_parts();
        let mut builder = Request::builder()
            .method(parts.method)
            .uri(uri)
            .header(header::HOST, "tauri.localhost")
            .header(header::ORIGIN, "tauri://localhost");
        copy_request_header(&mut builder, &parts.headers, header::RANGE);
        copy_request_header(&mut builder, &parts.headers, header::IF_NONE_MATCH);
        copy_request_header(&mut builder, &parts.headers, header::IF_MODIFIED_SINCE);
        let response = router
            .oneshot(
                builder
                    .body(Body::from(body))
                    .map_err(|error| DesktopCommandError::internal(error.to_string()))?,
            )
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, MAXIMUM_MEDIA_RESPONSE_BYTES)
            .await
            .map_err(|error| DesktopCommandError::internal(error.to_string()))?;
        let mut response = Response::builder().status(parts.status);
        for name in [
            header::CONTENT_TYPE,
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::CONTENT_DISPOSITION,
            header::ETAG,
            header::LAST_MODIFIED,
            header::CACHE_CONTROL,
        ] {
            if let Some(value) = parts.headers.get(&name) {
                response = response.header(name, value);
            }
        }
        response
            .body(bytes.to_vec())
            .map_err(|error| DesktopCommandError::internal(error.to_string()))
    }
}

#[tauri::command]
pub(crate) async fn desktop_call(
    state: State<'_, DesktopBridge>,
    call: DesktopCall,
) -> Result<Value, DesktopCommandError> {
    state.dispatch(call).await
}

#[tauri::command]
pub(crate) async fn desktop_binary(
    state: State<'_, DesktopBridge>,
    path: String,
) -> Result<tauri::ipc::Response, DesktopCommandError> {
    state
        .dispatch_binary(&path)
        .await
        .map(tauri::ipc::Response::new)
}

#[tauri::command]
pub(crate) async fn desktop_upload(
    state: State<'_, DesktopBridge>,
    request: tauri::ipc::Request<'_>,
) -> Result<Value, DesktopCommandError> {
    let path = request
        .headers()
        .get("x-vibe-upload-path")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| DesktopCommandError::invalid("missing upload path"))?;
    let file_name = request
        .headers()
        .get("x-vibe-filename-hex")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| DesktopCommandError::invalid("missing upload file name"))?;
    let project_id = request
        .headers()
        .get("x-vibe-project-id")
        .and_then(|value| value.to_str().ok());
    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        tauri::ipc::InvokeBody::Json(_) => {
            return Err(DesktopCommandError::invalid(
                "upload body must be raw bytes",
            ));
        }
    };
    state
        .dispatch_upload(path, &decode_hex(file_name)?, project_id, bytes)
        .await
}
