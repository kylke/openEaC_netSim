// SPDX-License-Identifier: Apache-2.0
//! The JSON API: each request becomes a call on the Workspace.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::http::{request::Parts, Method, StatusCode};
use netsim_core::paths::{abspath, strerror};
use serde_json::{json, Value};

use super::request::{body, optional, text, truthy};
use super::response::ApiError;
use super::Server;

impl Server {
    /// Answers with the Workspace's state, or what `browse` finds.
    pub(super) fn api(
        &self,
        method: &Method,
        path: &str,
        query: &HashMap<String, String>,
        parts: &Parts,
        raw: &[u8],
    ) -> Result<String, ApiError> {
        let ws = &self.workspace;
        let segments: Vec<&str> = path.trim_matches('/').split('/').skip(1).collect();
        // the index of an ECU under test, in digits only: usize would take "+1" too
        let index = |s: &str| {
            if s.bytes().all(|b| b.is_ascii_digit()) {
                s.parse::<usize>().ok()
            } else {
                None
            }
        };
        match (method.as_str(), segments.as_slice()) {
            ("GET", ["state"]) => {}
            ("GET", ["browse"]) => {
                let path = query.get("path").map(String::as_str).unwrap_or("");
                if path.contains('\0') {
                    return Err(ApiError(StatusCode::BAD_REQUEST, "bad path".into()));
                }
                return Ok(browse(path)?.to_string());
            }
            ("POST", ["ecus"]) => {
                let body = body(parts, raw)?;
                ws.add_ecu(text(&body, "manifest")?, truthy(body.get("attach")))?;
            }
            ("DELETE", ["ecus", i]) if index(i).is_some() => ws.remove_ecu(index(i).unwrap())?,
            ("PATCH", ["ecus", i]) if index(i).is_some() => {
                let attach = truthy(body(parts, raw)?.get("attach"));
                ws.set_attach(index(i).unwrap(), attach)?;
            }
            ("PUT", ["network"]) => {
                let body = body(parts, raw)?;
                ws.set_network(optional(&body, "file")?, optional(&body, "value")?)?;
            }
            ("PUT", ["rest-of-bus"]) => ws.set_rest_of_bus(truthy(body(parts, raw)?.get("enabled")))?,
            ("PUT", ["pace"]) => ws.set_pace(text(&body(parts, raw)?, "pace")?)?,
            ("POST", ["open"]) => ws.open(text(&body(parts, raw)?, "path")?)?,
            ("POST", ["save"]) => {
                ws.save(optional(&body(parts, raw)?, "path")?)?;
            }
            ("POST", ["start"]) => ws.start()?,
            ("POST", ["stop"]) => ws.stop(),
            _ => return Err(ApiError(StatusCode::NOT_FOUND, format!("no {method} {path}"))),
        }
        Ok(ws.state())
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::gui::server::Files;
    use crate::gui::workspace::Workspace;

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
        let dir = std::env::temp_dir().join(format!("netsim-gui-browse-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("www/assets")).unwrap();
        std::fs::write(dir.join("www/index.html"), "<html></html>").unwrap();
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
