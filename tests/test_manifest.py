# SPDX-License-Identifier: Apache-2.0
"""ECU Manifests (spec/ecu-manifest.md): what is read, what is refused."""
import json
import os

import pytest

from conftest import DOOR_STAR, needs_openeac
from netsim import ManifestError, load_manifest, load_network


def write(folder, data, name="door.ecu.json"):
    path = folder / name
    path.write_text(json.dumps(data))
    return str(path)


DOOR = {
    "format": "netsim-ecu/1",
    "application": "door",
    "ecu": "Door",
    "network": {"file": "../networks/door.star", "value": "DOOR"},
    "command": ["./door-run", "--fast"],
    "channels": [{"bus": "Body", "kind": "can", "controller": 0, "socket": "door.can0.sock"}],
}


def test_paths_are_relative_to_the_manifest(tmp_path):
    manifest = load_manifest(write(tmp_path, DOOR))
    assert manifest.application == "door" and manifest.ecu == "Door"
    assert manifest.directory == str(tmp_path)
    assert manifest.command == (str(tmp_path / "door-run"), "--fast")  # only the program is a path
    assert manifest.network_file == os.path.normpath(tmp_path / ".." / "networks" / "door.star")
    assert manifest.network_value == "DOOR"
    (channel,) = manifest.channels
    assert (channel.bus, channel.kind, channel.controller, channel.socket) == ("Body", "can", 0, str(tmp_path / "door.can0.sock"))


def test_a_program_without_a_slash_is_found_on_path(tmp_path):
    manifest = load_manifest(write(tmp_path, DOOR | {"command": ["qemu-system-arm", "./door.elf"]}))
    assert manifest.command == ("qemu-system-arm", "./door.elf")


def test_absolute_paths_stay(tmp_path):
    data = DOOR | {"channels": [{"bus": "Body", "kind": "can", "socket": "/run/door.sock"}]}
    assert load_manifest(write(tmp_path, data)).channels[0].socket == "/run/door.sock"


def test_only_format_application_ecu_and_channels_are_required(tmp_path):
    data = {k: DOOR[k] for k in ("format", "application", "ecu", "channels")}
    manifest = load_manifest(write(tmp_path, data))
    assert manifest.command is None and manifest.network_file is None and manifest.network_value is None


@pytest.mark.parametrize(
    "change,message",
    [
        ({"format": "netsim-ecu/2"}, "format 'netsim-ecu/2' is not known"),
        ({"colour": "red"}, "unknown key 'colour'"),
        ({"ecu": ""}, "ecu must be a non-empty string"),
        ({"command": []}, "command must be a non-empty list"),
        ({"command": "./door-run"}, "command must be a non-empty list"),
        ({"network": {"value": "DOOR"}}, "network.file must be"),
        ({"network": {"file": "x.star", "values": "DOOR"}}, "unknown network key 'values'"),
        ({"channels": []}, "channels must be a non-empty list"),
        ({"channels": [{"bus": "Body", "kind": "ethernet", "socket": "s"}]}, "channel kind 'ethernet' is not known"),
        ({"channels": [{"bus": "Body", "kind": "can", "socket": "a"}, {"bus": "Body", "kind": "can", "socket": "b"}]}, "bus `Body` has two"),
        ({"channels": [{"bus": "Body", "kind": "can", "socket": "s", "controller": -1}]}, "controller must be"),
        ({"channels": [{"bus": "Body", "kind": "can"}]}, r"channels\[0\].socket must be"),
    ],
)
def test_refused(tmp_path, change, message):
    with pytest.raises(ManifestError, match=message):
        load_manifest(write(tmp_path, DOOR | change))


def test_not_json(tmp_path):
    path = tmp_path / "door.ecu.json"
    path.write_text("{")
    with pytest.raises(ManifestError, match="not JSON"):
        load_manifest(str(path))


def test_missing_file(tmp_path):
    with pytest.raises(ManifestError, match="No such file"):
        load_manifest(str(tmp_path / "none.ecu.json"))


@needs_openeac
def test_check_against_the_network(tmp_path):
    network = load_network(DOOR_STAR)
    load_manifest(write(tmp_path, DOOR)).check(network)
    with pytest.raises(ManifestError, match="ECU `Gateway` is not in network DOOR"):
        load_manifest(write(tmp_path, DOOR | {"ecu": "Gateway"})).check(network)


def test_an_attach_only_manifest_has_no_process(tmp_path):
    data = {k: DOOR[k] for k in ("format", "application", "ecu", "channels")}
    with pytest.raises(ManifestError, match="can only be attached to"):
        load_manifest(write(tmp_path, data)).ecu_process()
