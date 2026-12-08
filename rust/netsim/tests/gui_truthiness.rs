// SPDX-License-Identifier: Apache-2.0
//! The GUI server's API (docs/design/gui-server.md, The API): "Booleans are taken
//! as JSON truthiness", and browsing refuses a path with a NUL character.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Gui {
    child: Child,
    port: String,
    token: String,
}

impl Gui {
    fn start() -> Gui {
        let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
            .args(["gui", "--port", "0", "--no-browser"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap()).read_line(&mut line).unwrap();
        let found = regex::Regex::new(r"^netsim: GUI at http://127\.0\.0\.1:(\d+)/#token=(\S+)\n$")
            .unwrap()
            .captures(&line)
            .map(|c| (c[1].to_string(), c[2].to_string()));
        let Some((port, token)) = found else {
            let _ = child.kill();
            panic!("{line:?}");
        };
        Gui { child, port, token }
    }

    /// The status and the JSON body of one request.
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let mut connection = std::net::TcpStream::connect(("127.0.0.1", self.port.parse::<u16>().unwrap())).unwrap();
        let body = body.map(Value::to_string).unwrap_or_default();
        write!(
            connection,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Netsim-Token: {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            self.token,
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        connection.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{answer}"));
        let status = head
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("{head}"));
        (status, serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}")))
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                let _ = self.child.kill();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn booleans_are_taken_as_json_truthiness() {
    let gui = Gui::start();
    let cases = [
        (json!({"enabled": true}), true),
        (json!({"enabled": false}), false),
        (json!({"enabled": 0}), false),
        (json!({"enabled": 2}), true),
        (json!({"enabled": 0.0}), false),
        (json!({"enabled": 0.5}), true),
        (json!({"enabled": ""}), false),
        (json!({"enabled": "no"}), true),
        (json!({"enabled": []}), false),
        (json!({"enabled": [0]}), true),
        (json!({"enabled": {}}), false),
        (json!({"enabled": {"a": 0}}), true),
        (json!({"enabled": null}), false),
        (json!({}), false),
    ];
    for (body, expected) in cases {
        // From the other value each time, so that every answer shows a change.
        gui.call("PUT", "/api/rest-of-bus", Some(&json!({"enabled": !expected})));
        let (status, state) = gui.call("PUT", "/api/rest-of-bus", Some(&body));
        assert_eq!(status, 200, "{body}: {state}");
        assert_eq!(state["setup"]["rest_of_bus"], json!(expected), "{body}: {state}");
    }
}

#[test]
fn browsing_refuses_a_path_with_a_nul_character() {
    let gui = Gui::start();
    let (status, answer) = gui.call("GET", "/api/browse?path=%2Ftmp%00x", None);
    assert_eq!((status, answer), (400, json!({"error": "bad path"})));
    let (status, _) = gui.call("GET", "/api/browse?path=%2Ftmp", None);
    assert_eq!(status, 200);
}
