# SPDX-License-Identifier: Apache-2.0
"""Shared fixtures. Tests that need openEaC (its network.star and example
networks, its spec, its built Door ECU) find it through OPENEAC_DIR (default:
../openEaC next to this repository, or ../.. when this is openEaC's tools/netsim
submodule) and are skipped without it: nothing of the network model is copied
here (adr/0001)."""
import json
import os
import socket
import threading

import pytest

from netsim import load_network
from netsim.channel import cobs_encode, frame_record

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _openeac_dir():
    if "OPENEAC_DIR" in os.environ:
        return os.path.abspath(os.environ["OPENEAC_DIR"])
    around = os.path.abspath(os.path.join(ROOT, "..", ".."))  # openEaC/tools/netsim
    if os.path.exists(os.path.join(around, "domains", "communication", "network.star")):
        return around
    return os.path.abspath(os.path.join(ROOT, "..", "openEaC"))


OPENEAC_DIR = _openeac_dir()
NETWORK_STAR = os.path.join(OPENEAC_DIR, "domains", "communication", "network.star")
BODY_STAR = os.path.join(OPENEAC_DIR, "testbed", "networks", "oem", "body.star")
DOOR_STAR = os.path.join(OPENEAC_DIR, "testbed", "networks", "door-supplier", "door.star")



def pytest_configure(config):
    """NETSIM_REQUIRE_OPENEAC=1 (CI, when it can check openEaC out): a missing
    openEaC fails the run instead of skipping the tests that need it."""
    if os.environ.get("NETSIM_REQUIRE_OPENEAC") and not os.path.exists(NETWORK_STAR):
        raise pytest.UsageError(f"NETSIM_REQUIRE_OPENEAC is set, but openEaC is not at {OPENEAC_DIR}")


needs_openeac = pytest.mark.skipif(
    not os.path.exists(NETWORK_STAR), reason=f"openEaC not found at {OPENEAC_DIR} (set OPENEAC_DIR)"
)


@pytest.fixture(scope="session")
def body():
    """The OEM's Network Description."""
    if not os.path.exists(BODY_STAR):
        pytest.skip(f"openEaC not found at {OPENEAC_DIR} (set OPENEAC_DIR)")
    return load_network(BODY_STAR, "BODY")


@pytest.fixture(scope="session")
def door_network():
    """The body network as the Door's supplier extends it."""
    if not os.path.exists(DOOR_STAR):
        pytest.skip(f"openEaC not found at {OPENEAC_DIR} (set OPENEAC_DIR)")
    return load_network(DOOR_STAR, "DOOR")


def write_manifest(folder, channels, ecu="Door", network=None, value=None, command=None, name="door.ecu.json"):
    """Writes an ECU Manifest; channels: bus -> socket path. Returns its path."""
    data = {
        "format": "netsim-ecu/1",
        "application": "door",
        "ecu": ecu,
        "channels": [{"bus": bus, "kind": "can", "socket": str(socket)} for bus, socket in channels.items()],
    }
    if network is not None:
        data["network"] = {"file": str(network)} | ({"value": value} if value else {})
    if command is not None:
        data["command"] = command
    path = os.path.join(folder, name)
    with open(path, "w") as f:
        json.dump(data, f)
    return path


def hello(version=2, controller=0):
    return cobs_encode(bytes([0x00, version, controller]))


def frame_bytes(can_id, data, time_us=0):
    return cobs_encode(frame_record(can_id, data, time_us=time_us))


class FakeEcuSide:
    """The ECU side of a Bus Channel, as the emulator serves it: a Unix socket
    server for one client. send() writes bytes to the client; received holds what
    the client wrote."""

    def __init__(self, path):
        self.path = path
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        self.server.listen(1)
        self.client = None
        self.received = bytearray()
        self.connected = threading.Event()
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._thread.start()

    def _serve(self):
        try:
            self.client, _ = self.server.accept()
        except OSError:
            return
        self.connected.set()
        while True:
            try:
                chunk = self.client.recv(4096)
            except OSError:
                return
            if not chunk:
                return
            self.received += chunk

    def send(self, data):
        assert self.connected.wait(5), "no client connected"
        self.client.sendall(data)

    def hello_requests(self):
        """How many hello requests the client sent."""
        return [raw for raw in bytes(self.received).split(b"\0") if raw].count(b"\x02\x02")

    def frames(self):
        """The frame records the client sent, as (can_id, data)."""
        from netsim.channel import Frame, cobs_decode, parse_record

        out = []
        for raw in bytes(self.received).split(b"\0"):
            if raw:
                record = parse_record(cobs_decode(raw))
                if isinstance(record, Frame):
                    out.append((record.can_id, record.data))
        return out

    def close(self):
        for s in (self.client, self.server):
            if s is not None:
                try:
                    s.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                s.close()


@pytest.fixture
def ecu_side(tmp_path):
    sides = []

    def make(name="can0.sock"):
        side = FakeEcuSide(str(tmp_path / name))
        sides.append(side)
        return side

    yield make
    for side in sides:
        side.close()
