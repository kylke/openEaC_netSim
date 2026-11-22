# SPDX-License-Identifier: Apache-2.0
"""Networks read with the Config Generator's Starlark engine, from their file's path."""
import os

import pytest
import starlark

from conftest import BODY_STAR, DOOR_STAR, NETWORK_STAR, needs_openeac
from netsim import NetworkError, load_network


def test_body_is_plain_data(body):
    assert list(body.buses) == ["Body"]
    assert body.ecus == ["Door", "Bcm"]
    assert [f["name"] for f in body.sent_by("Door")] == ["DoorStatus", "DoorWindow"]
    assert body.frame_of["LockRequest"]["id"] == 0x200
    temp = body.signals["DoorTemp"]
    assert (temp["start_bit"], temp["bits"], temp["byte_order"], temp["signed"], temp["init"]) == (24, 8, "little", True, -40)
    assert list(temp["receivers"]) == ["Bcm"]
    assert temp["conversion"] == {"kind": "linear", "factor": 1, "offset": 0, "unit": "degC"}
    assert body.frames["BcmCommand"]["pdu"]["send"] == "mixed"


def test_the_door_supplier_extends_the_body_network(body, door_network):
    assert door_network.contributors == ["oem", "door-supplier"]
    lock = door_network.signals["LockRequest"]["receivers"]["Door"]
    assert lock["timeout_ms"] == 200 and lock["filled"] == {"timeout_ms": "door-supplier"}
    assert body.signals["LockRequest"]["receivers"]["Door"]["timeout_ms"] is None


@needs_openeac
def test_a_broken_network_fails_at_its_line(tmp_path):
    network_star = NETWORK_STAR
    broken = tmp_path / "broken.star"
    broken.write_text(
        f'load("{network_star}", "bus", "frame", "network", "signal")\n'
        'NET = network(language = 1, contributor = "oem", buses = [bus(name = "Body")], ecus = ["Door"], frames = [\n'
        '    frame(name = "Status", bus = "Body", id = 0x120, sender = "Door", period_ms = 10, signals = [\n'
        '        signal(name = "A", start_bit = 0, bits = 4),\n'
        '        signal(name = "B", start_bit = 2, bits = 4),\n'
        "    ]),\n"
        "])\n"
    )
    with pytest.raises(starlark.StarlarkError) as error:
        load_network(str(broken), "NET")
    assert f"{broken}:3, in <module>" in str(error.value)
    assert "signal `B`: overlaps signal `A` in frame `Status`" in str(error.value)


@needs_openeac
def test_the_value_is_found_when_the_file_defines_one():
    assert load_network(BODY_STAR).name == "BODY"
    door = load_network(DOOR_STAR)  # BODY, loaded, is not one of its values
    assert door.name == "DOOR" and door.contributors == ["oem", "door-supplier"]


@needs_openeac
def test_a_file_with_two_networks_needs_a_value(tmp_path):
    two = tmp_path / "two.star"
    two.write_text(f'load("{BODY_STAR}", "BODY")\nA = BODY\nB = BODY\nC = 1\n')
    with pytest.raises(NetworkError, match="several network values: A, B"):
        load_network(str(two))
    assert load_network(str(two), "B").name == "B"
    with pytest.raises(NetworkError, match="no value `D`"):
        load_network(str(two), "D")
    with pytest.raises(NetworkError, match="`C` is not a network"):
        load_network(str(two), "C")


def test_a_file_without_a_network(tmp_path):
    empty = tmp_path / "empty.star"
    empty.write_text("A = 1\n")
    with pytest.raises(NetworkError, match="no network value"):
        load_network(str(empty))


def test_an_unknown_language_is_refused(tmp_path):
    later = tmp_path / "later.star"
    later.write_text('NET = {"language": 2, "contributors": ["oem"], "buses": [], "ecus": [], "frames": []}\n')
    with pytest.raises(NetworkError, match="language 2 is not supported"):
        load_network(str(later))
