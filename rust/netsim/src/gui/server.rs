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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{header, request::Parts, Method, StatusCode};
use axum::response::Response;
use axum::Router;
use netsim_core::paths::strerror;

use super::workspace::Workspace;

mod api;
mod events;
mod files;
mod request;
mod response;

pub use files::Files;

use files::serve_static;
use request::query;
use response::{closing, error, json_response, ApiError};

pub const DEFAULT_PORT: u16 = 7420;
const MAX_BODY: usize = 1 << 20;

pub struct Server {
    workspace: Arc<Workspace>,
    token: String,
    files: Files,
    hosts: [String; 2],
    origins: [String; 2],
    closing: Arc<AtomicBool>,
}

/// 18 random bytes, as URL-safe base64.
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
