// SPDX-License-Identifier: Apache-2.0
//! The built front end's files.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use axum::body::Bytes;
use axum::http::{header, StatusCode};
use axum::response::Response;

use super::request::unquote;
use super::response::{error, respond};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/static_files.rs"));
}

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
pub(super) fn serve_static(files: &Files, path: &str) -> Response {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_paths_stay_in_the_front_end() {
        let dir = std::env::temp_dir().join(format!("netsim-gui-static-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("www/assets")).unwrap();
        std::fs::write(dir.join("www/index.html"), "<html></html>").unwrap();
        std::fs::write(dir.join("www/assets/app.js"), "1").unwrap();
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
}
