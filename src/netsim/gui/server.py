# SPDX-License-Identifier: Apache-2.0
"""The GUI's HTTP server (adr/0003): the built front end, and a JSON API that
turns requests into calls on the Workspace. Events reach the browser as
Server-Sent Events, in batches.

Only this machine may use it: it listens on 127.0.0.1, refuses a Host or an
Origin that is not its own (no DNS rebinding, no other web site), and every API
call carries the token printed with its URL (the page reads it from the URL's
fragment, which no request carries)."""
import hmac
import json
import mimetypes
import os
import queue
import secrets
import sys
import threading
import traceback
import urllib.parse
import webbrowser
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from ..manifest import ManifestError
from ..network import NetworkError
from ..simulation import SimulationError
from .workspace import WorkspaceError

STATIC = os.path.join(os.path.dirname(__file__), "static")  # the built front end (gui/ in the repository)
DEFAULT_PORT = 7420
BATCH_S = 0.05  # events reach the browser at most 20 times a second
KEEPALIVE_S = 15.0
HISTORY_CHUNK = 5000  # events per batch when a browser catches up
CLIENT_BACKLOG = 200_000  # events waiting for one browser; beyond, it is disconnected and catches up on reconnecting
MAX_BODY = 1 << 20

NOT_BUILT = """<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>netsim</title></head>
<body style="font-family: sans-serif; max-width: 40em; margin: 3em auto; padding: 0 16px">
<h1>netsim</h1>
<p>The GUI's front end is not built. In netsim's repository:</p>
<pre>cd gui &amp;&amp; npm ci --ignore-scripts &amp;&amp; npm run build</pre>
<p>then reload this page. The API is up: <code>/api/state</code>.</p>
</body></html>
"""


class Server(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, workspace, port=DEFAULT_PORT, token=None, static=STATIC, host="127.0.0.1"):
        self.workspace = workspace
        self.token = token or secrets.token_urlsafe(18)
        self.static = os.path.realpath(static)
        self.closing = threading.Event()
        super().__init__((host, port), Handler)
        port = self.server_port
        self.hosts = {f"127.0.0.1:{port}", f"localhost:{port}"}
        self.origins = {f"http://{h}" for h in self.hosts}

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server_port}/#token={self.token}"

    def close(self):
        self.closing.set()
        self.shutdown()
        self.server_close()


class ApiError(Exception):
    def __init__(self, status, text):
        super().__init__(text)
        self.status = status


ERRORS = (WorkspaceError, ManifestError, NetworkError, SimulationError)


class Handler(BaseHTTPRequestHandler):
    server_version = "netsim"
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass  # a request log would drown the notes

    # Responses

    def _send(self, status, body, content_type, headers=()):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("X-Content-Type-Options", "nosniff")
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def _json(self, status, data):
        self._send(status, json.dumps(data).encode(), "application/json")

    def _error(self, status, text):
        self._json(status, {"error": text})

    # Who may call

    def _allowed(self):
        if self.headers.get("Host") not in self.server.hosts:
            self._error(HTTPStatus.FORBIDDEN, "unexpected Host")
            return False
        origin = self.headers.get("Origin")
        if origin is not None and origin not in self.server.origins:
            self._error(HTTPStatus.FORBIDDEN, "unexpected Origin")
            return False
        return True

    def _authorized(self, query):
        given = self.headers.get("X-Netsim-Token") or query.get("token", [""])[0]
        return hmac.compare_digest(given.encode(), self.server.token.encode())

    def _read_body(self):
        """Reads the request's body before anything is answered, so that a
        reused connection never sees its rest as the next request. False when
        it cannot be read (the connection is then closed)."""
        self._raw = b""
        text = self.headers.get("Content-Length")
        if text is None:
            return True
        if not text.strip().isdigit():
            self.close_connection = True
            self._error(HTTPStatus.BAD_REQUEST, "bad Content-Length")
            return False
        length = int(text)
        if length > MAX_BODY:
            self.close_connection = True
            self._error(HTTPStatus.REQUEST_ENTITY_TOO_LARGE, "body too large")
            return False
        self._raw = self.rfile.read(length)
        return True

    def _body(self):
        if self.headers.get("Content-Type", "").split(";")[0].strip() != "application/json":
            raise ApiError(HTTPStatus.UNSUPPORTED_MEDIA_TYPE, "send application/json")
        try:
            data = json.loads(self._raw or b"{}")
        except json.JSONDecodeError as error:
            raise ApiError(HTTPStatus.BAD_REQUEST, f"not JSON: {error}")
        if not isinstance(data, dict):
            raise ApiError(HTTPStatus.BAD_REQUEST, "send a JSON object")
        return data

    # Dispatch

    def do_GET(self):
        self._handle("GET")

    def do_HEAD(self):
        self._handle("HEAD")

    def do_POST(self):
        self._handle("POST")

    def do_PUT(self):
        self._handle("PUT")

    def do_PATCH(self):
        self._handle("PATCH")

    def do_DELETE(self):
        self._handle("DELETE")

    def _handle(self, method):
        if not self._read_body() or not self._allowed():
            return
        url = urllib.parse.urlsplit(self.path)
        query = urllib.parse.parse_qs(url.query)
        if not url.path.startswith("/api/"):
            if method in ("GET", "HEAD"):
                self._static(url.path)
            else:
                self._error(HTTPStatus.METHOD_NOT_ALLOWED, "not allowed")
            return
        if not self._authorized(query):
            self._error(HTTPStatus.UNAUTHORIZED, "missing or wrong token: open the URL netsim gui printed")
            return
        try:
            if (method, url.path) == ("GET", "/api/events"):
                self._events(query)
                return
            if (method, url.path) == ("GET", "/api/trace.jsonl"):
                self._export()
                return
            self._json(HTTPStatus.OK, self._api(method, url.path, query))
        except ApiError as error:
            self._error(error.status, str(error))
        except ERRORS as error:
            self._error(HTTPStatus.BAD_REQUEST, str(error))
        except (BrokenPipeError, ConnectionResetError):
            self.close_connection = True
        except Exception as error:  # a bug: answer, and say it on the terminal
            traceback.print_exc()
            self.close_connection = True
            self._error(HTTPStatus.INTERNAL_SERVER_ERROR, f"{type(error).__name__}: {error}")

    def _api(self, method, path, query):
        ws = self.server.workspace
        parts = path.strip("/").split("/")[1:]  # after "api"
        route = (method, parts[0] if parts else "")
        if route == ("GET", "state"):
            return ws.state()
        if route == ("GET", "browse"):
            path = query.get("path", [""])[0]
            if "\0" in path:
                raise ApiError(HTTPStatus.BAD_REQUEST, "bad path")
            return browse(path)
        if route == ("POST", "ecus") and len(parts) == 1:
            body = self._body()
            ws.add_ecu(_text(body, "manifest"), bool(body.get("attach", False)))
        elif route in (("PATCH", "ecus"), ("DELETE", "ecus")) and len(parts) == 2 and parts[1].isdigit():
            if method == "DELETE":
                ws.remove_ecu(int(parts[1]))
            else:
                ws.set_attach(int(parts[1]), bool(self._body().get("attach")))
        elif route == ("PUT", "network"):
            body = self._body()
            ws.set_network(_optional(body, "file"), _optional(body, "value"))
        elif route == ("PUT", "rest-of-bus"):
            ws.set_rest_of_bus(bool(self._body().get("enabled")))
        elif route == ("POST", "open"):
            ws.open(_text(self._body(), "path"))
        elif route == ("POST", "save"):
            ws.save(_optional(self._body(), "path"))
        elif route == ("POST", "start"):
            ws.start()
        elif route == ("POST", "stop"):
            ws.stop()
        else:
            raise ApiError(HTTPStatus.NOT_FOUND, f"no {method} {path}")
        return ws.state()

    # Events

    def _write_event(self, kind, data, seq=None):
        text = (f"id: {seq}\n" if seq is not None else "") + f"event: {kind}\ndata: {json.dumps(data)}\n\n"
        self.wfile.write(text.encode())
        self.wfile.flush()

    def _events(self, query):
        """Server-Sent Events: "state" (the Workspace's), then "batch" events
        (lists of Workspace events): what was missed since `after` (or the
        Last-Event-ID a reconnecting browser sends), then the live ones."""
        ws = self.server.workspace
        try:
            after = int(self.headers.get("Last-Event-ID") or query.get("after", ["0"])[0])
        except ValueError:
            after = 0
        pending = queue.SimpleQueue()
        unsubscribe = ws.subscribe(pending.put)  # before reading the history: nothing falls in between
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        last = after
        try:
            state = ws.state()
            new_netsim = state["seq"] < after  # a netsim started anew: everything is new
            if new_netsim:
                last = after = 0
            self._write_event("state", state)
            if new_netsim:  # the browser drops what it holds of the old one
                self._write_event("batch", [{"seq": 0, "type": "reset"}])
            if 0 < after < ws.reset_seq:  # a Simulation started since: its Trace starts anew
                self._write_event("batch", [{"seq": ws.reset_seq, "type": "reset"}], ws.reset_seq)
                last = max(last, ws.reset_seq)
            history = ws.history_since(after)
            for i in range(0, len(history), HISTORY_CHUNK):
                chunk = history[i : i + HISTORY_CHUNK]
                last = chunk[-1]["seq"]
                self._write_event("batch", chunk, last)
            while not self.server.closing.is_set():
                try:
                    first = pending.get(timeout=KEEPALIVE_S)
                except queue.Empty:
                    self.wfile.write(b": keepalive\n\n")
                    self.wfile.flush()
                    continue
                if pending.qsize() > CLIENT_BACKLOG:
                    return  # too far behind: it reconnects and catches up from the history
                self.server.closing.wait(BATCH_S)
                batch = [first]
                while True:
                    try:
                        batch.append(pending.get_nowait())
                    except queue.Empty:
                        break
                batch = [e for e in batch if e["seq"] > last]
                if batch:
                    last = batch[-1]["seq"]
                    self._write_event("batch", batch, last)
        except (BrokenPipeError, ConnectionResetError):
            pass
        finally:
            unsubscribe()

    def _export(self):
        lines = "".join(json.dumps(e["entry"]) + "\n" for e in self.server.workspace.history_since(0) if e["type"] == "trace")
        self._send(
            HTTPStatus.OK,
            lines.encode(),
            "application/x-ndjson",
            [("Content-Disposition", 'attachment; filename="trace.jsonl"'), ("Cache-Control", "no-store")],
        )

    # The front end

    def _static(self, path):
        root = self.server.static
        name = "index.html" if path in ("", "/") else urllib.parse.unquote(path.lstrip("/"))
        if "\0" in name:
            self._error(HTTPStatus.NOT_FOUND, "not found")
            return
        full = os.path.realpath(os.path.join(root, name))
        if not full.startswith(root + os.sep) or not os.path.isfile(full):
            if name == "index.html":
                self._send(HTTPStatus.OK, NOT_BUILT.encode(), "text/html; charset=utf-8", [("Cache-Control", "no-store")])
            else:
                self._error(HTTPStatus.NOT_FOUND, "not found")
            return
        with open(full, "rb") as f:
            body = f.read()
        content_type = mimetypes.guess_type(full)[0] or "application/octet-stream"
        if content_type.startswith("text/") or content_type in ("application/javascript", "image/svg+xml"):
            content_type += "; charset=utf-8"
        # Vite names its assets by their hash: they never change. index.html does.
        cache = "public, max-age=31536000, immutable" if name.startswith("assets/") else "no-store"
        self._send(HTTPStatus.OK, body, content_type, [("Cache-Control", cache)])


def _optional(body, key):
    value = body.get(key)
    if value is not None and not isinstance(value, str):
        raise ApiError(HTTPStatus.BAD_REQUEST, f"{key} must be a string")
    return value or None


def _text(body, key):
    value = body.get(key)
    if not isinstance(value, str) or not value:
        raise ApiError(HTTPStatus.BAD_REQUEST, f"{key} must be a non-empty string")
    return value


KINDS = {".ecu.json": "manifest", ".sim.json": "simulation", ".star": "network"}


def browse(path):
    """A folder, as the GUI's file picker shows it: its folders, ECU Manifests,
    Simulation files and network files (a browser cannot give a file's path)."""
    path = os.path.abspath(os.path.expanduser(path or os.getcwd()))
    if os.path.isfile(path):
        path = os.path.dirname(path)
    try:
        names = sorted(os.listdir(path), key=str.lower)
    except OSError as error:
        raise ApiError(HTTPStatus.BAD_REQUEST, f"{path}: {error.strerror or error}")
    entries = []
    for name in names:
        if name.startswith("."):
            continue
        full = os.path.join(path, name)
        if os.path.isdir(full):
            entries.append({"name": name, "path": full, "kind": "folder"})
            continue
        for suffix, kind in KINDS.items():
            if name.endswith(suffix):
                entries.append({"name": name, "path": full, "kind": kind})
                break
    entries.sort(key=lambda e: e["kind"] != "folder")
    parent = os.path.dirname(path)
    return {"path": path, "parent": parent if parent != path else None, "entries": entries}


def serve(workspace, port=DEFAULT_PORT, open_browser=True, ready=None):
    """Serves the GUI until interrupted; then stops the Simulation."""
    server = Server(workspace, port)
    print(f"netsim: GUI at {server.url}", file=sys.stderr, flush=True)
    if open_browser:
        try:
            webbrowser.open(server.url)  # may do nothing (WSL without a browser bridge): the URL is printed
        except Exception:
            pass
    if ready is not None:
        ready(server)
    try:
        server.serve_forever(poll_interval=0.2)
    except KeyboardInterrupt:
        pass
    finally:
        server.closing.set()
        server.server_close()
        workspace.close()
