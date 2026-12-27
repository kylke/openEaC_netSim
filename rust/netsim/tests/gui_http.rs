// SPDX-License-Identifier: Apache-2.0
//! `netsim gui`'s answers to HTTP requests, as docs/design/gui-server.md
//! ("Requests and answers") says them, through the command itself: methods
//! outside the API, bodies too large, bodies that are not a JSON object, and
//! the headers of every answer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// A `netsim gui` on a free port, stopped when dropped.
struct Gui {
    child: Child,
    port: u16,
    token: String,
}

impl Gui {
    fn start() -> Gui {
        let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
            .args(["gui", "--port", "0", "--no-browser"])
            .current_dir(std::env::temp_dir())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap()).read_line(&mut line).unwrap();
        let found = regex::Regex::new(r"^netsim: GUI at http://127\.0\.0\.1:(\d+)/#token=(\S+)\n$")
            .unwrap()
            .captures(&line)
            .map(|c| (c[1].parse::<u16>().unwrap(), c[2].to_string()));
        let Some((port, token)) = found else {
            let _ = child.kill();
            panic!("{line:?}");
        };
        Gui { child, port, token }
    }

    /// Sends `head` (the request line and headers, without the empty line
    /// that ends them) and `body`; returns the answer once the server closed
    /// the connection, or after 5 s.
    fn raw(&self, head: &str, body: &str) -> Answer {
        let mut connection = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        connection.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(connection, "{head}\r\nHost: 127.0.0.1:{}\r\n\r\n{body}", self.port).unwrap();
        let mut bytes = Vec::new();
        let closed = connection.read_to_end(&mut bytes).is_ok();
        Answer::parse(&String::from_utf8_lossy(&bytes), closed)
    }

    /// A request that closes its connection, with the token and a JSON body.
    fn request(&self, method: &str, path: &str, body: &str) -> Answer {
        let head = format!(
            "{method} {path} HTTP/1.1\r\nX-Netsim-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close",
            self.token,
            body.len()
        );
        self.raw(&head, body)
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Answer {
    status: u16,
    /// Header names in lowercase.
    headers: Vec<(String, String)>,
    body: String,
    /// The server closed the connection.
    closed: bool,
}

impl Answer {
    fn parse(text: &str, closed: bool) -> Answer {
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{text:?}"));
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        let headers = lines
            .map(|l| l.split_once(':').unwrap())
            .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        Answer {
            status,
            headers,
            body: body.to_string(),
            closed,
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// Content-Type, Content-Length (the body's) and nosniff, as every answer has.
    fn has_the_common_headers(&self) {
        assert!(self.header("content-type").is_some(), "{:?}", self.headers);
        assert_eq!(
            self.header("content-length"),
            Some(self.body.len().to_string().as_str()),
            "{:?}",
            self.headers
        );
        assert_eq!(self.header("x-content-type-options"), Some("nosniff"), "{:?}", self.headers);
    }
}

#[test]
fn a_method_other_than_get_or_head_outside_the_api_is_not_allowed() {
    let gui = Gui::start();
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        let answer = gui.request(method, "/", "{}");
        assert_eq!(answer.status, 405, "{method}: {}", answer.body);
        assert_eq!(answer.header("content-type"), Some("application/json"));
        assert!(answer.body.starts_with("{\"error\":"), "{}", answer.body);
        answer.has_the_common_headers();
    }
    assert_eq!(gui.raw("HEAD / HTTP/1.1\r\nConnection: close", "").status, 200);
}

#[test]
fn a_body_above_1_mib_is_refused_and_its_connection_closed() {
    let gui = Gui::start();
    // Only the head is sent: the answer must not wait for 1 MiB that never comes.
    let head = format!(
        "POST /api/save HTTP/1.1\r\nX-Netsim-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}",
        gui.token,
        1024 * 1024 + 1
    );
    let answer = gui.raw(&head, "");
    assert_eq!(answer.status, 413, "{}", answer.body);
    assert!(answer.closed, "the connection stays open");
    answer.has_the_common_headers();
}

#[test]
fn a_body_of_exactly_1_mib_is_taken() {
    let gui = Gui::start();
    // A JSON object padded with spaces to the limit itself.
    let body = format!("{{{}}}", " ".repeat(1024 * 1024 - 2));
    assert_eq!(body.len(), 1024 * 1024);
    let answer = gui.request("POST", "/api/stop", &body);
    assert_eq!(answer.status, 200, "{}", answer.body);
}

#[test]
fn a_body_that_is_not_a_json_object_is_a_bad_request() {
    let gui = Gui::start();
    for body in ["[]", "1", "\"x\"", "{"] {
        let answer = gui.request("POST", "/api/save", body);
        assert_eq!(answer.status, 400, "{body}: {}", answer.body);
        assert!(answer.body.starts_with("{\"error\":"), "{}", answer.body);
        answer.has_the_common_headers();
    }
}

#[test]
fn an_empty_body_counts_as_an_empty_object() {
    let gui = Gui::start();
    let answer = gui.request("PUT", "/api/rest-of-bus", "");
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("\"rest_of_bus\":false"), "{}", answer.body);
}

#[test]
fn every_answer_has_the_common_headers() {
    let gui = Gui::start();
    for (answer, status) in [
        (gui.request("GET", "/api/state", ""), 200),
        (gui.request("GET", "/api/nothing", ""), 404),
        (gui.raw("GET /api/state HTTP/1.1\r\nConnection: close", ""), 401),
        (gui.request("GET", "/no-such-file.js", ""), 404),
        (
            gui.raw("GET / HTTP/1.1\r\nOrigin: http://evil.example\r\nConnection: close", ""),
            403,
        ),
    ] {
        assert_eq!(answer.status, status, "{}", answer.body);
        answer.has_the_common_headers();
    }
}

#[test]
fn a_body_of_exactly_1_mib_is_read() {
    let gui = Gui::start();
    // Only a body above 1 MiB is refused: this one is read, and its JSON object taken.
    let object = "{\"enabled\": false}";
    let body = format!("{object}{}", " ".repeat(1024 * 1024 - object.len()));
    assert_eq!(body.len(), 1024 * 1024);
    let answer = gui.request("PUT", "/api/rest-of-bus", &body);
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("\"rest_of_bus\":false"), "{}", answer.body);
}

#[test]
fn a_route_with_more_segments_is_not_found() {
    let gui = Gui::start();
    for method in ["PATCH", "DELETE"] {
        let answer = gui.request(method, "/api/ecus/0/attach", "{\"attach\": true}");
        assert_eq!(answer.status, 404, "{method}: {}", answer.body);
        answer.has_the_common_headers();
    }
    for (method, path) in [
        ("GET", "/api/state/more"),
        ("GET", "/api/browse/more"),
        ("PUT", "/api/rest-of-bus/more"),
        ("POST", "/api/stop/more"),
    ] {
        let answer = gui.request(method, path, "{}");
        assert_eq!(answer.status, 404, "{method} {path}: {}", answer.body);
    }
}
