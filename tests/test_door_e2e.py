# SPDX-License-Identifier: Apache-2.0
"""End to end against openEaC's Door ECU Application, built at
testbed/build/mps2-an386/apps/door/. Its door-run script starts QEMU inside
openEaC's dev container (tools/dev), with the repository mounted: its Bus
Channel socket appears at the same place on the host. Skipped without the build,
podman, or the container image (never built from here: it is large)."""
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import threading
import time

import pytest

from conftest import DOOR_STAR, OPENEAC_DIR, write_manifest
from netsim import Ecu, RestOfBus, decode, load_network

DOOR_DIR = os.path.join(OPENEAC_DIR, "testbed", "build", "mps2-an386", "apps", "door")
DOOR_RUN = os.path.relpath(os.path.join(DOOR_DIR, "door-run"), OPENEAC_DIR)  # run from openEaC's root
SOCKET = os.path.join(DOOR_DIR, "door.can0.sock")
TOOLS_DEV = os.path.join(OPENEAC_DIR, "tools", "dev")
PERIOD_US = 100_000
TOLERANCE_US = 1_000  # task scheduling in the ECU, not host jitter: times are ECU times


def _why_not():
    if not os.path.exists(os.path.join(DOOR_DIR, "door.elf")):
        return f"the Door ECU is not built ({DOOR_DIR})"
    if shutil.which("podman") is None:
        return "podman is not installed"
    containerfile = os.path.join(OPENEAC_DIR, "tools", "container", "Containerfile")
    with open(containerfile, "rb") as f:
        tag = hashlib.sha256(f.read()).hexdigest()[:12]
    if subprocess.run(["podman", "image", "exists", f"localhost/openeac-dev:{tag}"]).returncode != 0:
        return f"openEaC's dev container image is not built (localhost/openeac-dev:{tag}; run openEaC/tools/dev once)"
    return None


pytestmark = pytest.mark.skipif(_why_not() is not None, reason=_why_not() or "")


def door_command():
    return [TOOLS_DEV, DOOR_RUN]


class Lines:
    def __init__(self, stream):
        self.lines = []
        threading.Thread(target=self._read, args=(stream,), daemon=True).start()

    def _read(self, stream):
        for line in stream:
            self.lines.append(line.rstrip("\r\n"))


def test_netsim_starts_the_door_from_its_manifest_and_plays_the_bcm(tmp_path):
    """The manifest's command runs from its folder (outside openEaC: tools/dev
    then runs it from openEaC's root, in the container)."""
    manifest = write_manifest(tmp_path, {"Body": SOCKET}, network=DOOR_STAR, command=door_command())
    netsim = subprocess.Popen(
        [sys.executable, "-m", "netsim.cli", "rest-of-bus", "--manifest", manifest, "--format", "jsonl", "--connect-timeout", "60"],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    err = Lines(netsim.stderr)
    try:
        deadline = time.monotonic() + 90
        while not any(line.startswith("door| LockRequest") for line in err.lines) and time.monotonic() < deadline:
            time.sleep(0.1)
        time.sleep(1.5)  # more than the 200 ms timeout, many times over
        netsim.send_signal(signal.SIGTERM)
        out = netsim.stdout.read()
        netsim.wait(timeout=30)
    finally:
        if netsim.poll() is None:
            netsim.kill()
    time.sleep(0.1)
    log = "\n".join(err.lines)
    assert netsim.returncode == 0, log
    assert "netsim: door: Bus Channel Body: controller 0, protocol version 2" in err.lines, log
    entries = [json.loads(line) for line in out.splitlines()]
    status = [e for e in entries if e["dir"] == "rx" and e["name"] == "DoorStatus"]
    assert len(status) >= 10, log
    assert status[0]["signals"] == {"DoorOpen": 0, "DoorLocked": 1, "DoorAngle": 0x123, "DoorTemp": 21}
    periods = [b["time_us"] - a["time_us"] for a, b in zip(status, status[1:])]
    assert all(abs(p - PERIOD_US) <= TOLERANCE_US for p in periods), periods
    assert all(e["problem"] is None for e in entries if e["dir"] == "rx")
    assert any(e["dir"] == "tx" and e["name"] == "BcmCommand" for e in entries)
    lock = [line for line in err.lines if line.startswith("door| LockRequest")]
    assert lock and "door| LockRequest lost" not in lock[: len(lock) - 1], log  # the last may follow netsim's stop
    assert not os.path.exists(SOCKET)


def next_status(door):
    while True:
        frame = door.channels["Body"].receive(timeout=2)
        assert frame is not None, "no DoorStatus within 2 s"
        if frame.can_id == 0x120:
            return frame


def test_the_library_runs_the_door_and_plays_the_bcm():
    network = load_network(DOOR_STAR)
    with Ecu(door_command(), {"Body": SOCKET}, connect_timeout=60, cwd=OPENEAC_DIR) as door:
        bcm = RestOfBus(network, "Door", door.channels).start()
        try:
            door.wait_console(r"^LockRequest 0$", timeout=10)
            door.drain_console()
            bcm.set(LockRequest=2)
            door.wait_console(r"^LockRequest 2$")
            next_status(door)  # possibly built before the request
            assert decode(network.frames["DoorStatus"], next_status(door).data)["DoorLocked"] == 0
            bcm.silence("Bcm")
            door.wait_console(r"^LockRequest lost$", timeout=2)
        finally:
            bcm.stop()
