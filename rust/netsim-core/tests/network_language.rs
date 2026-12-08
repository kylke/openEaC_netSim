// SPDX-License-Identifier: Apache-2.0
//! The Network Language a network value gives as a float
//! (docs/design/networks.md: netsim knows language 1 and refuses any other).

mod common;

use common::TempDir;
use netsim_core::network;

fn with_language(tmp: &TempDir, language: &str) -> Result<network::Network, network::NetworkError> {
    let file = tmp.write(
        &format!("net{}.star", language.replace('.', "_")),
        &format!("NET = {{\"language\": {language}, \"contributors\": [\"oem\"], \"buses\": [], \"ecus\": [], \"frames\": []}}\n"),
    );
    network::load(&file, None)
}

#[test]
fn a_float_language_other_than_1_is_refused() {
    let tmp = TempDir::new();
    for language in ["2.0", "1.5", "0.0"] {
        assert_eq!(
            with_language(&tmp, language).unwrap_err().to_string(),
            format!("network language {language} is not supported (known: [1])")
        );
    }
}

#[test]
fn language_1_given_as_a_float_is_language_1() {
    let tmp = TempDir::new();
    let net = with_language(&tmp, "1.0").unwrap();
    assert_eq!(net.contributors, ["oem"]);
}
