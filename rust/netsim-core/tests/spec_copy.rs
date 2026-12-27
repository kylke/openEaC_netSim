// SPDX-License-Identifier: Apache-2.0
//! spec/bus-channel.md and spec/step-protocol.md are openEaC's, copied verbatim under a header: fails
//! when openEaC's copy changed (then copy it again, and look at what changed).
//! Without openEaC, it passes with a note, unless NETSIM_REQUIRE_OPENEAC is
//! set.

mod common;

use std::path::Path;

use common::{needs_openeac, root};

/// The copy without its header (an HTML comment and the blank line after it).
fn body(text: &str) -> &str {
    assert!(text.starts_with("<!--"), "the copy lost its header");
    text[text.find("-->").unwrap() + 3..].trim_start_matches('\n')
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_specs_are_openeacs() {
    let Some(openeac) = needs_openeac() else { return };
    for name in ["spec/bus-channel.md", "spec/step-protocol.md"] {
        same(&root().join(name), &openeac.join(name));
    }
}

fn same(copy: &Path, original: &Path) {
    assert!(
        body(&read(copy)) == read(original),
        "{} differs from {}: copy it again",
        copy.display(),
        original.display()
    );
}
