// SPDX-License-Identifier: Apache-2.0
//! The answers the server gives.

use axum::body::Body;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::json;

use crate::gui::workspace::WorkspaceError;

/// An error answered as `{"error": text}`.
pub(super) struct ApiError(pub(super) StatusCode, pub(super) String);

impl From<WorkspaceError> for ApiError {
    fn from(e: WorkspaceError) -> ApiError {
        ApiError(StatusCode::BAD_REQUEST, e.0)
    }
}

pub(super) fn respond(status: StatusCode, body: impl Into<Body>, content_type: &str, headers: &[(header::HeaderName, &str)]) -> Response {
    let mut response = Response::new(body.into());
    *response.status_mut() = status;
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(content_type).expect("a header value"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    for (name, value) in headers {
        h.insert(name.clone(), HeaderValue::from_str(value).expect("a header value"));
    }
    response
}

pub(super) fn json_response(status: StatusCode, text: String) -> Response {
    respond(status, text, "application/json", &[])
}

pub(super) fn error(status: StatusCode, text: &str) -> Response {
    json_response(status, json!({ "error": text }).to_string())
}

/// The connection is closed after this answer.
pub(super) fn closing(mut response: Response) -> Response {
    response.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}
