// SPDX-License-Identifier: Apache-2.0
//! The GUI's HTTP server (`docs/design/gui-server.md`): the built front end,
//! and a JSON API that turns requests into calls on the Workspace. Events
//! reach the browser as Server-Sent Events, in batches.
//!
//! Only this machine may use it: it listens on 127.0.0.1, refuses a Host or
//! an Origin that is not its own (no DNS rebinding, no other web site), and
//! every API call carries the token printed with its URL (the page reads it
//! from the URL's fragment, which no request carries).
//!
//! axum on tokio only carries the requests: each one is handled on a
//! blocking thread, as the Workspace is, and each event stream has a thread
//! of its own that writes into the response's body.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, request::Parts, HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::Router;
use netsim_core::paths::{abspath, strerror};
use serde_json::{json, Map, Value};

use super::workspace::{Kind, Workspace, WorkspaceError};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/static_files.rs"));
}

pub const DEFAULT_PORT: u16 = 7420;
/// Events reach the browser at most 20 times a second.
const BATCH: Duration = Duration::from_millis(50);
const KEEPALIVE: Duration = Duration::from_secs(15);
/// Events per batch when a browser catches up.
const HISTORY_CHUNK: usize = 5000;
/// Events waiting for one browser; beyond, it is disconnected and catches up on reconnecting.
const CLIENT_BACKLOG: usize = 200_000;
const MAX_BODY: usize = 1 << 20;

const NOT_BUILT: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>netsim</title></head>
<body style="font-family: sans-serif; max-width: 40em; margin: 3em auto; padding: 0 16px">
<h1>netsim</h1>
<p>The GUI's front end is not built. In netsim's repository:</p>
<pre>cd gui &amp;&amp; npm ci --ignore-scripts &amp;&amp; npm run build</pre>
<p>then reload this page. The API is up: <code>/api/state</code>.</p>
</body></html>
"#;

/// Where the front end's files come from.
pub enum Files {
    /// Embedded at build time (build.rs).
    Embedded,
    /// A folder (for tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Folder(PathBuf),
}

impl Files {
    fn get(&self, name: &str) -> Option<Bytes> {
        match self {
            Files::Embedded => static_files().get(name).map(|b| Bytes::from_static(b)),
            Files::Folder(root) => {
                let full = root.join(name);
                full.is_file().then(|| std::fs::read(full).ok().map(Bytes::from)).flatten()
            }
        }
    }
}

pub struct Server {
    workspace: Arc<Workspace>,
    token: String,
    files: Files,
    hosts: [String; 2],
    origins: [String; 2],
    closing: Arc<AtomicBool>,
}

/// An error answered as `{"error": text}`.
struct ApiError(StatusCode, String);

impl From<WorkspaceError> for ApiError {
    fn from(e: WorkspaceError) -> ApiError {
        ApiError(StatusCode::BAD_REQUEST, e.0)
    }
}

/// 18 random bytes, URL-safe base64 (Python's `secrets.token_urlsafe(18)`).
fn new_token() -> String {
    let mut bytes = [0u8; 18];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("random bytes");
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(24);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8 | chunk[2] as u32;
        for shift in [18, 12, 6, 0] {
            out.push(ALPHABET[(n >> shift & 63) as usize] as char);
        }
    }
    out
}

/// Compares in a time that does not depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn respond(status: StatusCode, body: impl Into<Body>, content_type: &str, headers: &[(header::HeaderName, &str)]) -> Response {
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

fn json_response(status: StatusCode, text: String) -> Response {
    respond(status, text, "application/json", &[])
}

fn error(status: StatusCode, text: &str) -> Response {
    json_response(status, json!({ "error": text }).to_string())
}

/// The connection is closed after this answer.
fn closing(mut response: Response) -> Response {
    response.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

/// Percent-decoding, as Python's `urllib.parse.unquote` (`plus`: also `+` as a space).
fn unquote(text: &str, plus: bool) -> String {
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

/// The first value of each key of a query string (Python's `parse_qs`, which
/// leaves out empty values).
fn query(text: Option<&str>) -> HashMap<String, String> {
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

/// JSON truthiness, as Python's `bool()` of a parsed value.
fn truthy(value: Option<&Value>) -> bool {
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
fn optional<'a>(body: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok((!s.is_empty()).then_some(s.as_str())),
        Some(_) => Err(ApiError(StatusCode::BAD_REQUEST, format!("{key} must be a string"))),
    }
}

fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Result<&'a str, ApiError> {
    match body.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s),
        _ => Err(ApiError(StatusCode::BAD_REQUEST, format!("{key} must be a non-empty string"))),
    }
}

/// The request's JSON object; an empty body counts as `{}`.
fn body(parts: &Parts, raw: &[u8]) -> Result<Map<String, Value>, ApiError> {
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

const KINDS: [(&str, &str); 3] = [(".ecu.json", "manifest"), (".sim.json", "simulation"), (".star", "network")];

fn expanduser(path: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    match path.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| PathBuf::from(path)),
        Some(rest) if rest.starts_with('/') => home().map(|h| h.join(&rest[1..])).unwrap_or_else(|| PathBuf::from(path)),
        _ => PathBuf::from(path),
    }
}

/// A folder, as the GUI's file picker shows it: its folders, ECU Manifests,
/// Simulation files and network files (a browser cannot give a file's path).
fn browse(path: &str) -> Result<Value, ApiError> {
    let mut path = if path.is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    } else {
        expanduser(path)
    };
    path = abspath(&path);
    if path.is_file() {
        path = path.parent().map(Path::to_path_buf).unwrap_or(path);
    }
    let read = std::fs::read_dir(&path).map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{}: {}", path.display(), strerror(&e))))?;
    let mut names: Vec<String> = read
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    let mut entries = Vec::new();
    for name in names {
        if name.starts_with('.') {
            continue;
        }
        let full = path.join(&name);
        let kind = if full.is_dir() {
            Some("folder")
        } else {
            KINDS.iter().find(|(suffix, _)| name.ends_with(suffix)).map(|(_, k)| *k)
        };
        if let Some(kind) = kind {
            entries.push(json!({"name": name, "path": full.to_string_lossy(), "kind": kind}));
        }
    }
    entries.sort_by_key(|e| e["kind"] != "folder");
    let parent = path.parent().map(|p| p.to_string_lossy().into_owned());
    Ok(json!({"path": path.to_string_lossy(), "parent": parent, "entries": entries}))
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("svg") => "image/svg+xml; charset=utf-8",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("ico") => "image/vnd.microsoft.icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        _ => "application/octet-stream",
    }
}

fn static_files() -> &'static HashMap<&'static str, &'static [u8]> {
    static FILES: OnceLock<HashMap<&'static str, &'static [u8]>> = OnceLock::new();
    FILES.get_or_init(|| embedded::FILES.iter().copied().collect())
}

/// The front end's file at `path`: `/` is index.html; nothing outside it.
fn serve_static(files: &Files, path: &str) -> Response {
    let name = if path.is_empty() || path == "/" {
        "index.html".to_string()
    } else {
        unquote(path.trim_start_matches('/'), false)
    };
    if name.contains('\0') {
        return error(StatusCode::NOT_FOUND, "not found");
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return error(StatusCode::NOT_FOUND, "not found");
                }
            }
            part => parts.push(part),
        }
    }
    let name = parts.join("/");
    match files.get(&name) {
        Some(bytes) => {
            // Vite names its assets by their hash: they never change. index.html does.
            let cache = if name.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-store"
            };
            respond(StatusCode::OK, bytes, content_type(&name), &[(header::CACHE_CONTROL, cache)])
        }
        None if name == "index.html" => respond(
            StatusCode::OK,
            NOT_BUILT,
            "text/html; charset=utf-8",
            &[(header::CACHE_CONTROL, "no-store")],
        ),
        None => error(StatusCode::NOT_FOUND, "not found"),
    }
}

/// The body of an event stream: what its thread writes.
struct EventStream(tokio::sync::mpsc::Receiver<Bytes>);

impl futures_core::Stream for EventStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx).map(|item| item.map(Ok))
    }
}

/// `[e1, e2, ...]`: events as one JSON list.
fn json_list<'a>(events: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::from("[");
    for (i, e) in events.into_iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(e);
    }
    out.push(']');
    out
}

fn sse(kind: &str, data: &str, id: Option<u64>) -> Bytes {
    let id = id.map(|id| format!("id: {id}\n")).unwrap_or_default();
    Bytes::from(format!("{id}event: {kind}\ndata: {data}\n\n"))
}

impl Server {
    fn new(workspace: Arc<Workspace>, port: u16, token: String, files: Files) -> Server {
        let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        Server {
            workspace,
            token,
            files,
            origins: [format!("http://{}", hosts[0]), format!("http://{}", hosts[1])],
            hosts,
            closing: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Why a request is refused (403), if it is.
    fn allowed(&self, parts: &Parts) -> Result<(), &'static str> {
        let header = |name| parts.headers.get(name).map(|v| v.to_str().unwrap_or("\u{0}"));
        if !header(header::HOST).is_some_and(|h| self.hosts.iter().any(|x| x == h)) {
            return Err("unexpected Host");
        }
        if let Some(origin) = header(header::ORIGIN) {
            if !self.origins.iter().any(|x| x == origin) {
                return Err("unexpected Origin");
            }
        }
        Ok(())
    }

    fn authorized(&self, parts: &Parts, query: &HashMap<String, String>) -> bool {
        let given = parts
            .headers
            .get("x-netsim-token")
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty())
            .or(query.get("token").map(String::as_str))
            .unwrap_or("");
        same(given.as_bytes(), self.token.as_bytes())
    }

    /// One request, its body read: on a blocking thread.
    fn dispatch(self: &Arc<Self>, parts: Parts, raw: Bytes) -> Response {
        if let Err(refused) = self.allowed(&parts) {
            return error(StatusCode::FORBIDDEN, refused);
        }
        let path = parts.uri.path().to_string();
        let query = query(parts.uri.query());
        let method = parts.method.clone();
        if !path.starts_with("/api/") {
            return if method == Method::GET || method == Method::HEAD {
                serve_static(&self.files, &path)
            } else {
                error(StatusCode::METHOD_NOT_ALLOWED, "not allowed")
            };
        }
        if !self.authorized(&parts, &query) {
            return error(StatusCode::UNAUTHORIZED, "missing or wrong token: open the URL netsim gui printed");
        }
        if method == Method::GET && path == "/api/events" {
            return self.events(&parts, &query);
        }
        if method == Method::GET && path == "/api/trace.jsonl" {
            return self.export();
        }
        match self.api(&method, &path, &query, &parts, &raw) {
            Ok(text) => json_response(StatusCode::OK, text),
            Err(ApiError(status, text)) => error(status, &text),
        }
    }

    fn api(&self, method: &Method, path: &str, query: &HashMap<String, String>, parts: &Parts, raw: &[u8]) -> Result<String, ApiError> {
        let ws = &self.workspace;
        let segments: Vec<&str> = path.trim_matches('/').split('/').skip(1).collect();
        let first = segments.first().copied().unwrap_or("");
        let index = || {
            segments
                .get(1)
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<usize>().ok())
        };
        match (method.as_str(), first) {
            ("GET", "state") => {}
            ("GET", "browse") => {
                let path = query.get("path").map(String::as_str).unwrap_or("");
                if path.contains('\0') {
                    return Err(ApiError(StatusCode::BAD_REQUEST, "bad path".into()));
                }
                return Ok(browse(path)?.to_string());
            }
            ("POST", "ecus") if segments.len() == 1 => {
                let body = body(parts, raw)?;
                ws.add_ecu(text(&body, "manifest")?, truthy(body.get("attach")))?;
            }
            ("DELETE", "ecus") if segments.len() == 2 && index().is_some() => ws.remove_ecu(index().unwrap())?,
            ("PATCH", "ecus") if segments.len() == 2 && index().is_some() => {
                let attach = truthy(body(parts, raw)?.get("attach"));
                ws.set_attach(index().unwrap(), attach)?;
            }
            ("PUT", "network") => {
                let body = body(parts, raw)?;
                ws.set_network(optional(&body, "file")?, optional(&body, "value")?)?;
            }
            ("PUT", "rest-of-bus") => ws.set_rest_of_bus(truthy(body(parts, raw)?.get("enabled")))?,
            ("PUT", "simulation-time") => ws.set_simulation_time(truthy(body(parts, raw)?.get("enabled")))?,
            ("PUT", "pace") => ws.set_pace(text(&body(parts, raw)?, "pace")?)?,
            ("POST", "open") => ws.open(text(&body(parts, raw)?, "path")?)?,
            ("POST", "save") => {
                ws.save(optional(&body(parts, raw)?, "path")?)?;
            }
            ("POST", "start") => ws.start()?,
            ("POST", "stop") => ws.stop(),
            _ => return Err(ApiError(StatusCode::NOT_FOUND, format!("no {method} {path}"))),
        }
        Ok(ws.state())
    }

    /// Server-Sent Events: "state" (the Workspace's), then "batch" events
    /// (lists of Workspace events): what was missed since `after` (or the
    /// Last-Event-ID a reconnecting browser sends), then the live ones.
    fn events(self: &Arc<Self>, parts: &Parts, query: &HashMap<String, String>) -> Response {
        let after = parts
            .headers
            .get("last-event-id")
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty())
            .or(query.get("after").map(String::as_str))
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let listener = self.workspace.subscribe(); // before reading the history: nothing falls in between
        let (sender, receiver) = tokio::sync::mpsc::channel::<Bytes>(16);
        let server = self.clone();
        std::thread::Builder::new()
            .name("gui-stream".into())
            .spawn(move || {
                server.stream(&listener, after, &sender);
                server.workspace.unsubscribe(&listener);
            })
            .expect("a thread");
        let mut response = Response::new(Body::from_stream(EventStream(receiver)));
        let h = response.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::CONNECTION, HeaderValue::from_static("close"));
        response
    }

    fn stream(&self, listener: &Arc<super::workspace::Listener>, mut after: u64, out: &tokio::sync::mpsc::Sender<Bytes>) {
        let ws = &self.workspace;
        // false: the browser has gone, or was left behind
        let send = |bytes: Bytes| {
            let sent = out.blocking_send(bytes).is_ok();
            listener.progressed();
            sent && !listener.left_behind()
        };
        let state = ws.state();
        let seq: u64 = serde_json::from_str::<Value>(&state)
            .ok()
            .and_then(|s| s["seq"].as_u64())
            .unwrap_or(0);
        let new_netsim = seq < after; // a netsim started anew: everything is new
        if new_netsim {
            after = 0;
        }
        let mut last = after;
        if !send(sse("state", &state, None)) {
            return;
        }
        if new_netsim && !send(sse("batch", "[{\"seq\": 0, \"type\": \"reset\"}]", None)) {
            return; // the browser drops what it holds of the old one
        }
        let reset = ws.reset_seq();
        if 0 < after && after < reset {
            // a Simulation started since: its Trace starts anew
            if !send(sse("batch", &format!("[{{\"seq\": {reset}, \"type\": \"reset\"}}]"), Some(reset))) {
                return;
            }
            last = last.max(reset);
        }
        let history = ws.history_since(after);
        for chunk in history.chunks(HISTORY_CHUNK) {
            last = chunk[chunk.len() - 1].seq;
            if !send(sse("batch", &json_list(chunk.iter().map(|e| e.json.as_str())), Some(last))) {
                return;
            }
        }
        while !self.closing.load(Ordering::SeqCst) {
            if listener.wait(KEEPALIVE).is_none() {
                if !send(Bytes::from_static(b": keepalive\n\n")) {
                    return;
                }
                continue;
            }
            if listener.len() > CLIENT_BACKLOG {
                return; // too far behind: it reconnects and catches up from the history
            }
            std::thread::sleep(BATCH);
            let batch: Vec<_> = listener.take().into_iter().filter(|e| e.seq > last).collect();
            if let Some(end) = batch.last() {
                last = end.seq;
                if !send(sse("batch", &json_list(batch.iter().map(|e| e.json.as_str())), Some(last))) {
                    return;
                }
            }
        }
    }

    /// Every Trace entry the history holds, one JSON object per line.
    fn export(&self) -> Response {
        let mut text = String::new();
        for e in self.workspace.history_since(0) {
            if e.kind == Kind::Trace {
                // {"seq": n, "type": "trace", "entry": {...}}
                let at = e.json.find("\"entry\": ").expect("a trace event") + "\"entry\": ".len();
                text.push_str(&e.json[at..e.json.len() - 1]);
                text.push('\n');
            }
        }
        respond(
            StatusCode::OK,
            text,
            "application/x-ndjson",
            &[
                (header::CONTENT_DISPOSITION, "attachment; filename=\"trace.jsonl\""),
                (header::CACHE_CONTROL, "no-store"),
            ],
        )
    }
}

/// A request: its body read first (so that a connection kept alive never
/// takes its rest for the next request), then handled on a blocking thread.
async fn handle(State(server): State<Arc<Server>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if let Some(length) = parts.headers.get(header::CONTENT_LENGTH) {
        let text = length.to_str().unwrap_or("").trim();
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return closing(error(StatusCode::BAD_REQUEST, "bad Content-Length"));
        }
        if text.parse::<usize>().map_or(true, |n| n > MAX_BODY) {
            return closing(error(StatusCode::PAYLOAD_TOO_LARGE, "body too large"));
        }
    }
    let raw = match axum::body::to_bytes(body, MAX_BODY).await {
        Ok(raw) => raw,
        Err(_) => return closing(error(StatusCode::BAD_REQUEST, "cannot read the body")),
    };
    let s = server.clone();
    match tokio::task::spawn_blocking(move || s.dispatch(parts, raw)).await {
        Ok(response) => response,
        // a bug: the panic is on stderr already; answer, and close
        Err(e) => {
            let text = match e.try_into_panic() {
                Ok(p) => p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default(),
                Err(e) => e.to_string(),
            };
            closing(error(StatusCode::INTERNAL_SERVER_ERROR, &format!("panic: {text}")))
        }
    }
}

/// A server listening: its requests are served on tokio's threads until `close`.
pub struct Running {
    pub server: Arc<Server>,
    pub port: u16,
    runtime: tokio::runtime::Runtime,
}

impl Running {
    /// The URL to open, with the token in its fragment.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/#token={}", self.port, self.server.token)
    }

    /// Stops serving: event streams end, connections close.
    pub fn close(self) {
        self.server.closing.store(true, Ordering::SeqCst);
        self.runtime.shutdown_timeout(Duration::from_secs(1));
    }
}

/// Listens on 127.0.0.1:`port` (0: any free one) and serves the Workspace.
/// `token`: a new random one when `None`.
pub fn listen(workspace: Arc<Workspace>, port: u16, token: Option<String>, files: Files) -> Result<Running, String> {
    let refused = |e: std::io::Error| format!("cannot serve on 127.0.0.1:{port}: {} (choose another with --port)", strerror(&e));
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(refused)?;
    listener.set_nonblocking(true).map_err(refused)?;
    let port = listener.local_addr().map_err(refused)?.port();
    let server = Arc::new(Server::new(workspace, port, token.unwrap_or_else(new_token), files));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_io()
        .thread_name("gui-http")
        .build()
        .map_err(refused)?;
    let app = Router::new().fallback(handle).with_state(server.clone());
    let listener = {
        let _entered = runtime.enter(); // from_std needs the runtime's reactor
        tokio::net::TcpListener::from_std(listener).map_err(refused)?
    };
    runtime.spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(Running { server, port, runtime })
}

/// Serves the GUI until Ctrl-C or SIGTERM (`stop` turns true); then stops the
/// Simulation. Fails when it cannot listen on the port.
pub fn serve(workspace: Arc<Workspace>, port: u16, open_browser: bool, stop: impl Fn() -> bool) -> Result<(), String> {
    let running = listen(workspace.clone(), port, None, Files::Embedded)?;
    let url = running.url();
    eprintln!("netsim: GUI at {url}");
    if open_browser {
        // may do nothing (WSL without a browser bridge): the URL is printed
        let _ = std::process::Command::new("xdg-open")
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    while !stop() {
        std::thread::sleep(Duration::from_millis(50));
    }
    running.server.closing.store(true, Ordering::SeqCst);
    workspace.close();
    running.close();
    Ok(())
}

/// How a request's path and query are read (docs/design/gui-server.md):
/// what the HTTP tests in tests.rs do not reach.
#[cfg(test)]
mod request_tests {
    use super::*;

    /// A front end of its own for each test: `name`, under the temporary folder.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("netsim-gui-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("www/assets")).unwrap();
        std::fs::write(dir.join("www/index.html"), "<html></html>").unwrap();
        std::fs::write(dir.join("www/assets/app.js"), "1").unwrap();
        dir
    }

    #[test]
    fn static_paths_stay_in_the_front_end() {
        let dir = folder("static");
        let files = Files::Folder(dir.join("www"));
        let status = |path: &str| serve_static(&files, path).status();
        assert_eq!(status("/assets/app.js"), StatusCode::OK);
        // A path is percent-decoded only: `+` stays a `+`.
        std::fs::write(dir.join("www/a+b.js"), "1").unwrap();
        assert_eq!(status("/a+b.js"), StatusCode::OK);
        assert_eq!(status("/a%2Bb.js"), StatusCode::OK);
        assert_eq!(status("/a b.js"), StatusCode::NOT_FOUND);
        assert_eq!(status("/assets/../index.html"), StatusCode::OK, "`..` within the front end");
        assert_eq!(status("/../index.html"), StatusCode::NOT_FOUND, "`..` above it");
        assert_eq!(status("/assets/../../www/index.html"), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_query_leaves_out_empty_values() {
        let q = query(Some("after=&token=abc&token=def&x"));
        assert_eq!(q.get("token").map(String::as_str), Some("abc"), "the first value");
        assert!(!q.contains_key("after") && !q.contains_key("x"), "{q:?}");
        // Keys and values are form-decoded: `+` is a space, as parse_qs reads it.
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

    /// `/api/ecus/<index>` takes digits only; anything else is no route (404),
    /// never an index read anyway.
    #[test]
    fn an_ecu_route_needs_a_numeric_index() {
        use netsim_core::simulation::SimulationSetup;
        let ws = Workspace::new(SimulationSetup::new(Vec::new()), None, Duration::from_secs(1), Vec::new());
        let server = Server::new(ws, 7420, "t".into(), Files::Folder(PathBuf::from("/nowhere")));
        let (parts, ()) = axum::http::Request::builder().body(()).unwrap().into_parts();
        for (method, path) in [
            (Method::DELETE, "/api/ecus/abc"),
            (Method::DELETE, "/api/ecus/"),
            (Method::PATCH, "/api/ecus/-1"),
        ] {
            match server.api(&method, path, &HashMap::new(), &parts, b"") {
                Err(ApiError(status, _)) => assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}"),
                Ok(_) => panic!("{method} {path} answered"),
            }
        }
    }

    #[test]
    fn browsing_nothing_is_the_current_folder_and_a_file_is_its_folder() {
        let here = abspath(&std::env::current_dir().unwrap());
        assert_eq!(
            browse("").unwrap_or_else(|e| panic!("{}", e.1))["path"],
            here.to_string_lossy().as_ref()
        );
        let dir = folder("browse");
        let listing = browse(&dir.join("www/index.html").to_string_lossy()).unwrap_or_else(|e| panic!("{}", e.1));
        assert_eq!(listing["path"], dir.join("www").to_string_lossy().as_ref());
        assert_eq!(listing["entries"][0]["name"], "assets");
        // Each group sorted by name ignoring case.
        for name in ["b.star", "A.star", "C.star"] {
            std::fs::write(dir.join("www").join(name), "").unwrap();
        }
        let listing = browse(&dir.join("www").to_string_lossy()).unwrap_or_else(|e| panic!("{}", e.1));
        let names: Vec<&str> = listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["name"].as_str())
            .filter(|n| n.ends_with(".star"))
            .collect();
        assert_eq!(names, ["A.star", "b.star", "C.star"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
