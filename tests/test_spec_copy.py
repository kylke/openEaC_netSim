# SPDX-License-Identifier: Apache-2.0
"""spec/bus-channel.md is openEaC's, copied verbatim under a header: fails when
openEaC's copy changed (then copy it again, and look at what changed)."""
import os

from conftest import OPENEAC_DIR, ROOT, needs_openeac

COPY = os.path.join(ROOT, "spec", "bus-channel.md")
ORIGINAL = os.path.join(OPENEAC_DIR, "spec", "bus-channel.md")


def body(text):
    """The copy without its header (an HTML comment and the blank line after it)."""
    assert text.startswith("<!--"), "the copy lost its header"
    return text[text.index("-->") + len("-->") :].lstrip("\n")


@needs_openeac
def test_the_spec_is_openeacs():
    with open(COPY) as copy, open(ORIGINAL) as original:
        assert body(copy.read()) == original.read(), f"{COPY} differs from {ORIGINAL}: copy it again"
