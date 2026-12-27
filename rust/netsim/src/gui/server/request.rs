// SPDX-License-Identifier: Apache-2.0
//! What a request says: its query, and the JSON of its body.

use std::collections::HashMap;

use axum::http::{header, request::Parts, StatusCode};
use serde_json::{Map, Value};

use super::response::ApiError;

/// Percent-decoding; an escape that is not one stays as it is (`plus`: also `+` as a space).
pub(super) fn unquote(text: &str, plus: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                out.push(b'%');
            }
            b'+' if plus => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The first value that is not empty of each key of a query string.
pub(super) fn query(text: Option<&str>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for pair in text.unwrap_or("").split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (key, value) = (unquote(key, true), unquote(value, true));
        if !value.is_empty() {
            out.entry(key).or_insert(value);
        }
    }
    out
}

/// JSON truthiness: false for a missing value, `null`, `false`, 0, and an empty
/// string, list or object.
pub(super) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// A string field, or `None` (also when empty).
pub(super) fn optional<'a>(body: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok((!s.is_empty()).then_some(s.as_str())),
        Some(_) => Err(ApiError(StatusCode::BAD_REQUEST, format!("{key} must be a string"))),
    }
}

pub(super) fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Result<&'a str, ApiError> {
    match body.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s),
        _ => Err(ApiError(StatusCode::BAD_REQUEST, format!("{key} must be a non-empty string"))),
    }
}

/// The request's JSON object; an empty body counts as `{}`.
pub(super) fn body(parts: &Parts, raw: &[u8]) -> Result<Map<String, Value>, ApiError> {
    let kind = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if kind.split(';').next().unwrap_or("").trim() != "application/json" {
        return Err(ApiError(StatusCode::UNSUPPORTED_MEDIA_TYPE, "send application/json".into()));
    }
    let data: Value = serde_json::from_slice(if raw.is_empty() { b"{}" } else { raw })
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("not JSON: {e}")))?;
    match data {
        Value::Object(o) => Ok(o),
        _ => Err(ApiError(StatusCode::BAD_REQUEST, "send a JSON object".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_leaves_out_empty_values() {
        let q = query(Some("after=&token=abc&token=def&x"));
        assert_eq!(q.get("token").map(String::as_str), Some("abc"), "the first value");
        assert!(!q.contains_key("after") && !q.contains_key("x"), "{q:?}");
        // Keys and values are form-decoded: `+` is a space.
        let q = query(Some("path=%2Fa+b&k%65y+2=1"));
        assert_eq!(q.get("path").map(String::as_str), Some("/a b"));
        assert_eq!(q.get("key 2").map(String::as_str), Some("1"));
    }

    #[test]
    fn percent_escapes_are_decoded_and_a_cut_one_is_kept() {
        assert_eq!(unquote("a%41%2fb", false), "aA/b");
        assert_eq!(unquote("a+b", true), "a b");
        assert_eq!(unquote("a+b", false), "a+b");
        // An escape cut by the end, or not hexadecimal, stays as it is (no panic).
        assert_eq!(unquote("a%4", false), "a%4");
        assert_eq!(unquote("%", false), "%");
        assert_eq!(unquote("%zz", false), "%zz");
        assert_eq!(query(Some("token=a%4")).get("token").map(String::as_str), Some("a%4"));
    }
}
