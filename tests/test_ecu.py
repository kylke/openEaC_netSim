# SPDX-License-Identifier: Apache-2.0
"""The ECU runner's console, on a stand-in ECU (a Python process printing lines):
each line is read once, by wait_console() or drain_console() (issue #2)."""
import sys
import time

import pytest

from netsim import Ecu



@pytest.fixture
def ecu():
    script = "import time\nfor line in ['A 1', 'B', 'A 2']:\n    print(line, flush=True)\n    time.sleep(0.05)\ntime.sleep(5)\n"
    with Ecu([sys.executable, "-c", script], {}) as ecu:
        yield ecu


def printed(ecu, count=3, timeout=10):
    """Waits until the stand-in printed count lines (read by the runner, not by
    wait_console): no fixed sleep, a loaded machine starts Python slowly."""
    deadline = time.monotonic() + timeout
    while len(ecu.console) < count:
        assert time.monotonic() < deadline, ecu.console
        time.sleep(0.01)


def test_a_line_printed_before_the_call_counts(ecu):
    printed(ecu)  # every line printed: the action's effect came before the wait
    assert ecu.wait_console(r"^A") == "A 1"


def test_each_line_is_read_once(ecu):
    assert ecu.wait_console(r"^A") == "A 1"
    assert ecu.wait_console(r"^A") == "A 2"  # B, before it, is read too
    with pytest.raises(AssertionError, match="no console line matching"):
        ecu.wait_console(r"^B", timeout=0.1)
    assert ecu.console == ["A 1", "B", "A 2"]


def test_drain_ignores_older_lines(ecu):
    printed(ecu)
    ecu.drain_console()
    with pytest.raises(AssertionError):
        ecu.wait_console(r"^A", timeout=0.1)


def test_on_console_sees_each_line():
    seen = []
    script = "for line in ['A 1', 'B']:\n    print(line, flush=True)\n"
    with Ecu([sys.executable, "-c", script], {}, on_console=seen.append) as ecu:
        ecu.process.wait(10)
        deadline = time.monotonic() + 5
        while len(seen) < 2 and time.monotonic() < deadline:
            time.sleep(0.01)
    assert seen == ["A 1", "B"]
