# SPDX-License-Identifier: Apache-2.0
"""The Signal codec gives the bytes openEaC's com-signals Module Test checks on
target (same Signal shapes as DoorStatus), and places Signals as network.star
does."""
import pytest

from conftest import BODY_STAR, DOOR_STAR, NETWORK_STAR, needs_openeac
from netsim import decode, encode, load_network, physical, raw
from netsim.codec import signal_bits
from netsim.network import evaluate


def test_initial_values(body):
    status = body.frames["DoorStatus"]
    assert encode(status)[:4] == bytes.fromhex("020000d8")


def test_little_big_endian_and_signed_signals(body):
    status = body.frames["DoorStatus"]
    values = {"DoorOpen": 1, "DoorLocked": 1, "DoorAngle": 0xABC, "DoorTemp": -5}
    data = encode(status, values)
    assert data[:4] == bytes.fromhex("030abcfb")
    assert decode(status, data) == values


def test_command(body):
    command = body.frames["BcmCommand"]
    assert encode(command, {"LockRequest": 2, "VehicleSpeed": 0x1234}) == bytes.fromhex("02341200")


def test_physical_values(body):
    speed = body.signals["VehicleSpeed"]
    assert physical(speed, 5000) == 50.0
    assert raw(speed, 50.0) == 5000
    door_open = body.signals["DoorOpen"]
    assert physical(door_open, 1) == "open"
    assert raw(door_open, "closed") == 0
    assert physical(body.signals["DoorAngle"], 7) == 7


@needs_openeac
@pytest.mark.parametrize("path,name", [(BODY_STAR, "BODY"), (DOOR_STAR, "DOOR")])
def test_signal_bits_is_network_stars(tmp_path, path, name):
    """codec.signal_bits copies network.star's (adr/0001): same bits for every
    Signal of openEaC's networks."""
    probe = tmp_path / "probe.star"
    probe.write_text(
        f'load("{NETWORK_STAR}", "signal_bits")\n'
        f'load("{path}", "{name}")\n'
        f'BITS = {{s["name"]: signal_bits(s) for f in {name}["frames"] for s in f["pdu"]["signals"]}}\n'
    )
    expected = evaluate(str(probe))["BITS"]
    network = load_network(path, name)
    assert expected and set(expected) == set(network.signals)
    for signal_name, signal in network.signals.items():
        assert signal_bits(signal) == expected[signal_name], signal_name


@needs_openeac
def test_signal_bits_is_network_stars_for_both_byte_orders(tmp_path):
    """The same, on Signals built by network.star's signal() at every start bit
    of 8 bytes, with lengths that cross byte boundaries."""
    probe = tmp_path / "grid.star"
    probe.write_text(
        f'load("{NETWORK_STAR}", "signal", "signal_bits")\n'
        "GRID = []\n"
        "def _grid():\n"
        "    for order in ['little', 'big']:\n"
        "        for start in range(64):\n"
        "            for bits in [1, 3, 8, 12, 17]:\n"
        "                s = signal(name = 'S', start_bit = start, bits = bits, byte_order = order)\n"
        "                GRID.append((s, signal_bits(s)))\n"
        "_grid()\n"
    )
    grid = evaluate(str(probe))["GRID"]
    assert len(grid) == 2 * 64 * 5
    for s, expected in grid:
        assert signal_bits(s) == list(expected), (s["byte_order"], s["start_bit"], s["bits"])
