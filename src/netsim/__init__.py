# SPDX-License-Identifier: Apache-2.0
"""Network Simulator: the Bus Side of the Bus Channels of emulated ECUs (openEaC
adr/0008, adr/0010). Reads networks (the OEM's Network Description, or a Network
Extension of it) from their Starlark files, runs ECUs under test from their ECU
Manifests, plays the Rest of Bus around them and shows the Trace (Simulation)."""
from .channel import PROTOCOL_VERSION, BusChannel, Frame, ProtocolError
from .codec import decode, encode, physical, raw
from .ecu import Ecu
from .manifest import EcuManifest, ManifestError, load_manifest
from .network import Network, NetworkError, load_network
from .rest_of_bus import RestOfBus
from .simulation import SetupEcu, Simulation, SimulationError, SimulationSetup, load_setup
from .trace import Trace

__all__ = [
    "BusChannel",
    "Ecu",
    "EcuManifest",
    "Frame",
    "ManifestError",
    "Network",
    "NetworkError",
    "PROTOCOL_VERSION",
    "ProtocolError",
    "RestOfBus",
    "SetupEcu",
    "Simulation",
    "SimulationError",
    "SimulationSetup",
    "Trace",
    "decode",
    "encode",
    "load_manifest",
    "load_setup",
    "load_network",
    "physical",
    "raw",
]
