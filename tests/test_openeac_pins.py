# SPDX-License-Identifier: Apache-2.0
"""netsim's one dependency, starlark-pyo3, is at the version openEaC's dev container
pins (the engine of its Config Generator, adr/0001): openEaC's Black-box Tests run
netsim with that container's copy. Once openEaC's Black-box Tests are in Rust
(openEaC#51), its container pins no starlark-pyo3 any more: then the Rust netsim's
pin (the starlark crate at generator/Cargo.lock's version) is the one that counts."""
import os
import re

import pytest

from conftest import OPENEAC_DIR, ROOT, needs_openeac

CONTAINERFILE = os.path.join(OPENEAC_DIR, "tools", "container", "Containerfile")


@needs_openeac
def test_starlark_pyo3_is_at_openeacs_version():
    with open(CONTAINERFILE) as f:
        openeac = re.search(r"^ARG STARLARK_PYO3_VERSION=(\S+)$", f.read(), re.MULTILINE)
    if not openeac:
        pytest.skip("openEaC no longer pins starlark-pyo3 (its Black-box Tests use the Rust netsim)")
    with open(os.path.join(ROOT, "pyproject.toml")) as f:
        ours = re.search(r'"starlark-pyo3==([^"]+)"', f.read())
    assert ours, "pyproject.toml does not pin starlark-pyo3"
    assert ours.group(1) == openeac.group(1), "starlark-pyo3: change pyproject.toml (and uv.lock) to openEaC's version"
