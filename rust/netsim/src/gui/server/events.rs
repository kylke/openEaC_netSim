// SPDX-License-Identifier: Apache-2.0
//! What the server tells a browser as it happens: the event stream, and the
//! Trace as a file.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, request::Parts, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::Value;

use super::response::respond;
use super::Server;
use crate::gui::workspace::{Kind, Listener};

/// Events reach the browser at most 20 times a second.
const BATCH: Duration = Duration::from_millis(50);
const KEEPALIVE: Duration = Duration::from_secs(15);
/// Events per batch when a browser catches up.
const HISTORY_CHUNK: usize = 5000;
/// Events that may wait for one browser; with more, it is disconnected and catches up on reconnecting.
const CLIENT_BACKLOG: usize = 200_000;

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
    /// Server-Sent Events: "state" (the Workspace's), then "batch" events
    /// (lists of Workspace events): what was missed since `after` (or the
    /// Last-Event-ID a reconnecting browser sends), then the live ones.
    pub(super) fn events(self: &Arc<Self>, parts: &Parts, query: &HashMap<String, String>) -> Response {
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

    fn stream(&self, listener: &Arc<Listener>, mut after: u64, out: &tokio::sync::mpsc::Sender<Bytes>) {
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
    pub(super) fn export(&self) -> Response {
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
