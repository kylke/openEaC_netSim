// SPDX-License-Identifier: Apache-2.0
//! Embeds the GUI's built front end (gui/: `npm run build`, which writes it
//! into gui/dist/static/) in netsim, when it is there at build time
//! (PERF_REWRITE_PLAN.md, Q21). Without it, netsim gui serves a page that
//! says how to build it: `cargo build` never needs Node.
//!
//! It writes $OUT_DIR/static_files.rs: `static FILES: &[(&str, &[u8])]`, each
//! file's path below that folder and its bytes (include_bytes!).

use std::fmt::Write;
use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest.join("../../gui/dist");
    let root = dist.join("static");
    // Its parent, which is always there (it holds a .gitignore): it changes when
    // static/ appears or goes. Not gui/ itself, which holds node_modules/.
    println!("cargo:rerun-if-changed={}", dist.display());
    if root.exists() {
        println!("cargo:rerun-if-changed={}", root.display());
    }
    let mut found = Vec::new();
    files(&root, &mut found);
    let mut code = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for path in &found {
        let name = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        let full = path.canonicalize().unwrap();
        let _ = writeln!(code, "    ({name:?}, include_bytes!({:?})),", full.display().to_string());
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("static_files.rs");
    std::fs::write(out, code).unwrap();
}
