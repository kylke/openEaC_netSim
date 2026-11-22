# SPDX-License-Identifier: Apache-2.0
"""Networks: plain Starlark values (openEaC adr/0008, adr/0009), the OEM's
Network Description or a Network Extension of it, read with starlark-rust
(starlark-pyo3), the engine of openEaC's Config Generator (adr/0001).

A network file is given by its path; it load()s openEaC's network.star itself,
by a path relative to the file. Every object of the value is complete (fields
left unset hold their default), so nothing here applies defaults."""
import os
import re

import starlark

LANGUAGES = [1]


class NetworkError(ValueError):
    """A network file that does not give one network this tool can read."""


def evaluate(path):
    """Evaluates the Starlark file at path; returns its module. load() paths are
    relative to the loading file, as in the Config Generator."""
    path = os.path.normpath(path)
    with open(path) as f:
        ast = starlark.parse(path, f.read(), starlark.Dialect.extended())
    module = starlark.Module()
    loader = starlark.FileLoader(lambda p: evaluate(os.path.join(os.path.dirname(path), p)).freeze())
    starlark.eval(module, ast, starlark.Globals.standard(), loader)
    return module


class Network:
    """A network(...) or extend(...) value: buses, ECUs, frames (each with its
    PDU and the PDU's signals), and the Contributors, in order."""

    def __init__(self, value, name=None):
        if value["language"] not in LANGUAGES:
            raise NetworkError(f"network language {value['language']} is not supported (known: {LANGUAGES})")
        self.name = name
        self.value = value
        self.language = value["language"]
        self.contributors = list(value["contributors"])
        self.buses = {b["name"]: b for b in value["buses"]}
        self.ecus = [e["name"] for e in value["ecus"]]
        self.ecu_info = {e["name"]: e for e in value["ecus"]}
        self.frames = {f["name"]: f for f in value["frames"]}
        self.signals = {}
        self.frame_of = {}
        self._by_id = {}
        for f in value["frames"]:
            self._by_id[(f["bus"], f["id"])] = f
            for s in f["pdu"]["signals"]:
                self.signals[s["name"]] = s
                self.frame_of[s["name"]] = f

    def frame_by_id(self, bus, can_id):
        return self._by_id.get((bus, can_id))

    def sent_by(self, ecu):
        return [f for f in self.frames.values() if f["sender"] == ecu]


def _is_network(value):
    return isinstance(value, dict) and "language" in value and "contributors" in value


def _top_level_names(path):
    """Names assigned at the top of the file (the module gives no list of its own)."""
    with open(path) as f:
        return re.findall(r"^([A-Za-z]\w*)\s*=", f.read(), re.MULTILINE)


def load_network(path, name=None):
    """The network `name` defined by the file at path; without name, the one
    network value the file defines. Errors in the file are starlark.StarlarkError,
    with the file and line of the faulty call."""
    module = evaluate(path)
    if name is None:
        found = [n for n in dict.fromkeys(_top_level_names(path)) if _is_network(module[n])]
        if len(found) != 1:
            raise NetworkError(
                f"{path}: defines {'no network value' if not found else 'several network values: ' + ', '.join(found)}; name one with --value"
            )
        name = found[0]
    value = module[name]
    if value is None:
        raise NetworkError(f"{path}: defines no value `{name}`")
    if not _is_network(value):
        raise NetworkError(f"{path}: `{name}` is not a network(...) or extend(...) value")
    return Network(value, name)
