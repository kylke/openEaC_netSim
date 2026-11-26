# SPDX-License-Identifier: Apache-2.0
"""ECU Manifests (spec/ecu-manifest.md): how to run one ECU Application and
attach to it. A build writes them, or anyone can write one by hand."""
import json
import os
from dataclasses import dataclass

from .ecu import Ecu

FORMAT = "netsim-ecu/1"
KINDS = ("can",)
_KEYS = {"format", "application", "ecu", "network", "command", "channels"}
_NETWORK_KEYS = {"file", "value"}
_CHANNEL_KEYS = {"bus", "kind", "controller", "socket"}


class ManifestError(ValueError):
    pass


@dataclass(frozen=True)
class ManifestChannel:
    bus: str
    kind: str
    socket: str  # absolute
    controller: int | None = None


@dataclass(frozen=True)
class EcuManifest:
    path: str  # absolute
    application: str
    ecu: str
    channels: tuple[ManifestChannel, ...]
    command: tuple[str, ...] | None = None  # None: attach only
    network_file: str | None = None  # absolute
    network_value: str | None = None

    @property
    def directory(self):
        return os.path.dirname(self.path)

    def check(self, network):
        """Raises ManifestError when the ECU or a bus is not in the network."""
        if self.ecu not in network.ecus:
            raise ManifestError(f"{self.path}: ECU `{self.ecu}` is not in network {network.name} (it has {', '.join(network.ecus)})")
        for channel in self.channels:
            if channel.bus not in network.buses:
                raise ManifestError(
                    f"{self.path}: bus `{channel.bus}` is not in network {network.name} (it has {', '.join(network.buses)})"
                )

    def ecu_process(self, connect_timeout=5.0, **options):
        """The Ecu that runs this ECU Application: its command, from the
        manifest's folder, with its Bus Channels in the manifest's order;
        options go to Ecu (listeners, queue_received, exits_with_ecu)."""
        if self.command is None:
            raise ManifestError(f"{self.path}: no command: the ECU can only be attached to")
        return Ecu(
            list(self.command),
            {c.bus: c.socket for c in self.channels},
            connect_timeout=connect_timeout,
            cwd=self.directory,
            **options,
        )


def _fail(path, text):
    raise ManifestError(f"{path}: {text}")


def _string(path, value, where):
    if not isinstance(value, str) or not value:
        _fail(path, f"{where} must be a non-empty string")
    return value


def _unknown(path, data, known, where):
    extra = sorted(set(data) - known)
    if extra:
        _fail(path, f"unknown {where}key{'s' if len(extra) > 1 else ''} {', '.join(map(repr, extra))}")


def load_manifest(path):
    """Reads and checks an ECU Manifest. Relative paths in it are relative to
    its folder; the result holds them absolute."""
    path = os.path.abspath(path)
    try:
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
    except OSError as error:
        _fail(path, error.strerror or str(error))
    except json.JSONDecodeError as error:
        _fail(path, f"not JSON: {error}")
    if not isinstance(data, dict):
        _fail(path, "must be a JSON object")
    if data.get("format") != FORMAT:
        _fail(path, f"format {data.get('format')!r} is not known (this netsim reads {FORMAT!r})")
    _unknown(path, data, _KEYS, "")
    folder = os.path.dirname(path)

    def here(p):
        return os.path.normpath(os.path.join(folder, p))

    network_file = network_value = None
    if "network" in data:
        network = data["network"]
        if not isinstance(network, dict):
            _fail(path, "network must be an object")
        _unknown(path, network, _NETWORK_KEYS, "network ")
        network_file = here(_string(path, network.get("file"), "network.file"))
        if "value" in network:
            network_value = _string(path, network["value"], "network.value")

    command = None
    if "command" in data:
        command = data["command"]
        if not isinstance(command, list) or not command or not all(isinstance(a, str) and a for a in command):
            _fail(path, "command must be a non-empty list of strings")
        # The program is found from the manifest's folder when it is a path, on PATH otherwise.
        command = (here(command[0]) if "/" in command[0] else command[0], *command[1:])

    channels = data.get("channels")
    if not isinstance(channels, list) or not channels:
        _fail(path, "channels must be a non-empty list")
    result, buses = [], set()
    for i, channel in enumerate(channels):
        where = f"channels[{i}]"
        if not isinstance(channel, dict):
            _fail(path, f"{where} must be an object")
        _unknown(path, channel, _CHANNEL_KEYS, f"{where} ")
        bus = _string(path, channel.get("bus"), f"{where}.bus")
        if bus in buses:
            _fail(path, f"bus `{bus}` has two channels")
        buses.add(bus)
        kind = _string(path, channel.get("kind"), f"{where}.kind")
        if kind not in KINDS:
            _fail(path, f"{where}: channel kind {kind!r} is not known (this netsim knows {', '.join(KINDS)})")
        controller = channel.get("controller")
        if controller is not None and (not isinstance(controller, int) or isinstance(controller, bool) or controller < 0):
            _fail(path, f"{where}.controller must be a non-negative integer")
        socket = here(_string(path, channel.get("socket"), f"{where}.socket"))
        result.append(ManifestChannel(bus, kind, socket, controller))

    return EcuManifest(
        path=path,
        application=_string(path, data.get("application"), "application"),
        ecu=_string(path, data.get("ecu"), "ecu"),
        channels=tuple(result),
        command=command,
        network_file=network_file,
        network_value=network_value,
    )
