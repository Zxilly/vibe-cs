use axum::http::{Method, Response, StatusCode, Uri, header};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::validation::internal_uri;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DesktopMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl DesktopMethod {
    pub(super) fn as_http_method(self) -> Method {
        match self {
            Self::Get => Method::GET,
            Self::Post => Method::POST,
            Self::Put => Method::PUT,
            Self::Patch => Method::PATCH,
            Self::Delete => Method::DELETE,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DesktopCall {
    pub(crate) method: DesktopMethod,
    pub(crate) path: String,
    pub(crate) body: Option<Value>,
}

impl DesktopCall {
    pub(super) fn internal_uri(&self) -> Result<Uri, DesktopCommandError> {
        internal_uri(&self.path)
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct DesktopCommandError {
    pub(super) status: u16,
    code: String,
    message: String,
}

impl DesktopCommandError {
    pub(super) fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "invalid_desktop_command".to_owned(),
            message: message.into(),
        }
    }

    pub(super) fn internal(message: impl Into<String>) -> Self {
        Self {
            status: 500,
            code: "desktop_command_failed".to_owned(),
            message: message.into(),
        }
    }

    pub(super) fn from_problem(status: u16, problem: &Value) -> Self {
        let detail = problem.get("detail").unwrap_or(problem);
        let code = detail
            .get("code")
            .or_else(|| problem.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("desktop_command_rejected")
            .to_owned();
        let message = detail
            .get("message")
            .or_else(|| problem.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("The desktop command was rejected")
            .to_owned();
        Self {
            status,
            code,
            message,
        }
    }

    pub(super) fn into_response(self) -> Response<Vec<u8>> {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = serde_json::to_vec(&self).unwrap_or_default();
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, body.len())
            .body(body)
            .unwrap_or_else(|_| Response::new(Vec::new()))
    }
}
