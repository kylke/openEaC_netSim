// SPDX-License-Identifier: Apache-2.0
//! spec/bus-channel.md is openEaC's, copied verbatim under a header: fails
//! when openEaC's copy changed (then copy it again, and look at what changed).
//! Ported from tests/test_spec_copy.py. Without openEaC, it passes with a
//! note, unless NETSIM_REQUIRE_OPENEAC is set.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// openEaC: OPENEAC_DIR; else around this repository when it is openEaC's
/// tools/netsim submodule; else ../openEaC (as tests/conftest.py finds it).
fn openeac_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPENEAC_DIR") {
        return PathBuf::from(dir);
    }
    let around = root().join("../..");
    if around.join("domains/communication/network.star").exists() {
        return around;
    }
    root().join("../openEaC")
}

fn needs_openeac() -> Option<PathBuf> {
    let dir = openeac_dir();
    if dir.join("domains/communication/network.star").exists() {
        return Some(dir);
    }
    if std::env::var_os("NETSIM_REQUIRE_OPENEAC").is_some_and(|v| !v.is_empty()) {
        panic!("NETSIM_REQUIRE_OPENEAC is set, but openEaC is not at {}", dir.display());
    }
    eprintln!("skipped: openEaC is not at {} (set OPENEAC_DIR)", dir.display());
    None
}

/// The copy without its header (an HTML comment and the blank line after it).
fn body(text: &str) -> &str {
    assert!(text.starts_with("<!--"), "the copy lost its header");
    text[text.find("-->").unwrap() + 3..].trim_start_matches('\n')
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_spec_is_openeacs() {
    let Some(openeac) = needs_openeac() else { return };
    let copy = root().join("spec/bus-channel.md");
    let original = openeac.join("spec/bus-channel.md");
    assert!(
        body(&read(&copy)) == read(&original),
        "{} differs from {}: copy it again",
        copy.display(),
        original.display()
    );
}
