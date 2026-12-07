// SPDX-License-Identifier: Apache-2.0
//! The GUI's event stream as a browser opens it (docs/design/gui-server.md,
//! The event stream): Server-Sent Events, not cached, the connection closed at
//! its end, and the Workspace's state first.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Gui {
    child: Child,
    port: u16,
    token: String,
}

impl Gui {
    fn start() -> Gui {
        let dir = std::env::temp_dir();
        let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
            .args(["gui", "--port", "0", "--no-browser"])
            .current_dir(&dir)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap()).read_line(&mut line).unwrap();
        let found = regex::Regex::new(r"^netsim: GUI at http://127\.0\.0\.1:(\d+)/#token=(\S+)\n$")
            .unwrap()
            .captures(&line);
        let Some(found) = found else {
            let _ = child.kill();
            panic!("{line:?}");
        };
        Gui {
            port: found[1].parse().unwrap(),
            token: found[2].to_string(),
            child,
        }
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_event_stream_is_server_sent_events_not_cached_and_starts_with_the_state() {
    let gui = Gui::start();
    let mut connection = TcpStream::connect(("127.0.0.1", gui.port)).unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        connection,
        "GET /api/events?token={} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
        gui.token, gui.port
    )
    .unwrap();
    // The head and the first event, then no more: the stream does not end.
    let mut text = String::new();
    let mut buffer = [0u8; 4096];
    while !text.contains("\n\n") || !text.contains("data: ") {
        let n = connection.read(&mut buffer).expect("the head and the first event within 10 s");
        assert!(n > 0, "closed: {text}");
        text.push_str(&String::from_utf8_lossy(&buffer[..n]));
    }
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{text}"));
    let header = |name: &str| {
        head.lines().find_map(|l| {
            l.split_once(": ")
                .filter(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.to_string())
        })
    };
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(header("content-type").as_deref(), Some("text/event-stream"), "{head}");
    assert_eq!(header("cache-control").as_deref(), Some("no-store"), "{head}");
    assert_eq!(header("connection").as_deref(), Some("close"), "{head}");
    assert!(body.contains("event: state\n"), "{body}");
}
