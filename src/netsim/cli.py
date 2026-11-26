# SPDX-License-Identifier: Apache-2.0
"""netsim: the Bus Side of the Bus Channels of emulated ECUs.

Exit status: 0 when stopped (Ctrl-C, SIGTERM), when the ECU closes a Bus
Channel or when it exits; 1 when the ECU cannot be started or a Bus Channel
cannot be reached; 2 on a usage, manifest or network error;
3 when the ECU speaks a Bus Channel protocol version this tool does not know."""
import argparse
import signal
import sys
import threading
import time

import starlark

from .channel import BusChannel, ProtocolError
from .manifest import ManifestError, load_manifest
from .network import NetworkError, load_network
from .rest_of_bus import RestOfBus
from .show import show_json, show_text
from .trace import Trace

EXIT_OK, EXIT_CHANNEL, EXIT_USAGE, EXIT_PROTOCOL = 0, 1, 2, 3
START_S = 1.0  # how long a channel may stay silent at start, then how long its hello request may wait


class UsageError(Exception):
    pass


def _parser():
    network = argparse.ArgumentParser(add_help=False)
    network.add_argument(
        "--network", metavar="FILE", help="the OEM's Network Description (or a Network Extension of it), a .star file"
    )
    network.add_argument("--value", metavar="NAME", help="the network value the file defines (default: its only one)")

    ecus = argparse.ArgumentParser(add_help=False)
    ecus.add_argument(
        "--manifest",
        action="append",
        required=True,
        metavar="FILE",
        help="the ECU Manifest of the ECU under test (spec/ecu-manifest.md); its network is used when --network is not given",
    )
    ecus.add_argument(
        "--attach", action="store_true", help="connect to the ECU already running instead of starting it with the manifest's command"
    )
    ecus.add_argument("--connect-timeout", type=float, default=30.0, metavar="S", help="how long to wait for each socket (default 30 s)")
    ecus.add_argument("--format", choices=["text", "jsonl"], default="text", help="Trace format (default text)")

    parser = argparse.ArgumentParser(prog="netsim", description="The Bus Side of the CAN Bus Channels of emulated ECUs.")
    commands = parser.add_subparsers(dest="command", required=True, metavar="COMMAND")
    show = commands.add_parser("show", parents=[network], help="print a network: ECUs, buses, Frames and Signals")
    show.add_argument("--format", choices=["text", "json"], default="text")
    rob = commands.add_parser(
        "rest-of-bus",
        parents=[network, ecus],
        help="run the ECU under test, play every other ECU of the network around it, and print the Trace, until stopped",
    )
    rob.add_argument("--quiet", action="store_true", help="do not print the Trace")
    commands.add_parser(
        "trace", parents=[network, ecus], help="run the ECU under test and print each Frame it sends, decoded, with its ECU time"
    )
    return parser


def _note(text):
    print(f"netsim: {text}", file=sys.stderr, flush=True)


def _load(args, manifest=None):
    path, value = args.network, args.value
    if path is None and manifest is not None:
        path, value = manifest.network_file, manifest.network_value
    if path is None:
        raise UsageError("no network: give --network, or an ECU Manifest that names one")
    try:
        return load_network(path, value)
    except OSError as error:
        raise UsageError(f"{path}: {error.strerror}")
    except starlark.StarlarkError as error:
        raise UsageError(f"{path}: the network does not load:\n{error}")


def _manifest(args):
    if len(args.manifest) > 1:
        raise UsageError("one ECU under test for now: several come with the Simulation")
    return load_manifest(args.manifest[0])


def _note_hello(bus, channel, how="hello"):
    if how == "hello":
        _note(f"Bus Channel {bus}: controller {channel.hello[1]}, protocol version {channel.hello[0]}")
        return
    # A silent channel may be an ECU slower to start than the timeout: its
    # hello then answers the request as well, so say only what is known.
    joined = "joined a running ECU" if how == "running" else f"nothing within {START_S:g} s, asked for a hello"
    if channel.wait_hello(timeout=START_S):
        _note(f"Bus Channel {bus}: {joined}: controller {channel.hello[1]}, protocol version {channel.hello[0]}")
    elif channel.error is None:
        _note(f"Bus Channel {bus}: {joined}, no hello: assuming protocol version 1")


def _attach(manifest, args, listeners):
    connected = {}
    try:
        for channel in manifest.channels:
            try:
                connected[channel.bus] = BusChannel(channel.socket, args.connect_timeout, **listeners(channel.bus))
            except OSError as error:
                _note(f"Bus Channel {channel.bus}: cannot connect to {channel.socket}: {error.strerror or error}")
                for other in connected.values():
                    other.close()
                return None
        for bus, channel in connected.items():
            how = channel.start(timeout=START_S)
            if how != "closed":  # a closed channel is reported as any channel that closes
                _note_hello(bus, channel, how)
    except BaseException:
        for channel in connected.values():
            channel.close()
        raise
    return connected


def _session(args, network, manifest, play=False, quiet=False):
    """Starts the ECU under test (or attaches to it), plays the Rest of Bus
    (when play) and prints the Trace, until stopped, a channel closes or the
    ECU exits."""
    stop = threading.Event()
    main_thread = threading.current_thread() is threading.main_thread()
    previous = signal.signal(signal.SIGTERM, lambda *_: stop.set()) if main_thread else None
    ecu = None
    connected = {}
    rest = None
    trace = None if quiet else Trace(network, format=args.format, ecu=manifest.ecu)

    def listeners(bus):
        if trace is None:
            return {}
        return {
            "on_received": lambda frame, bus=bus: trace.received(bus, frame),
            "on_sent": lambda frame, bus=bus: trace.sent(bus, frame),
        }

    try:
        if args.attach or manifest.command is None:
            if not args.attach:
                _note(f"{manifest.application}: the manifest has no command: attaching to the running ECU")
            connected = _attach(manifest, args, listeners) or {}
            if not connected:
                return EXIT_CHANNEL
        else:
            ecu = manifest.ecu_process(
                args.connect_timeout,
                on_received=(lambda bus, frame: trace.received(bus, frame)) if trace else None,
                on_sent=(lambda bus, frame: trace.sent(bus, frame)) if trace else None,
                on_console=lambda line: print(f"{manifest.application}| {line}", file=sys.stderr, flush=True),
            )
            _note(f"{manifest.application}: starting {' '.join(manifest.command)}")
            try:
                ecu.start()
            except OSError as error:
                _note(f"{manifest.application}: cannot start: {error.strerror or error}")
                return EXIT_CHANNEL
            connected = ecu.channels
            for bus, channel in connected.items():
                _note_hello(bus, channel)
        if trace is not None:
            trace.start = time.monotonic()  # host time of tx lines: from when the channels started
        if play:
            rest = RestOfBus(network, manifest.ecu, connected).start()
        try:
            while not stop.is_set():
                for bus, channel in connected.items():
                    if channel.closed.is_set():
                        if channel.error is not None:
                            raise channel.error
                        _note(f"Bus Channel {bus} closed")
                        return EXIT_OK
                if ecu is not None and ecu.process.poll() is not None:
                    _note(f"{manifest.application} exited with status {ecu.process.returncode}")
                    return EXIT_OK
                stop.wait(0.05)
        except KeyboardInterrupt:
            pass
        return EXIT_OK
    finally:
        if rest is not None:
            rest.stop()
        if ecu is not None:
            ecu.stop()
        for channel in connected.values():
            channel.close()
        if main_thread:
            signal.signal(signal.SIGTERM, previous)


def _run(args):
    if args.command == "show":
        network = _load(args)
        sys.stdout.write(show_json(network) if args.format == "json" else show_text(network))
        return EXIT_OK
    manifest = _manifest(args)
    network = _load(args, manifest)
    manifest.check(network)
    _note(f"network {network.name}: {', '.join(network.contributors)}")
    if args.command == "trace":
        return _session(args, network, manifest)
    given = {c.bus for c in manifest.channels}
    for bus in network.buses:
        if bus not in given:
            _note(f"bus {bus} has no channel in the manifest: its Frames are not played")
    return _session(args, network, manifest, play=True, quiet=args.quiet)


def main(argv=None):
    args = _parser().parse_args(argv)
    try:
        return _run(args)
    except (UsageError, NetworkError, ManifestError) as error:
        _note(str(error))
        return EXIT_USAGE
    except ProtocolError as error:
        _note(str(error))
        return EXIT_PROTOCOL
    except KeyboardInterrupt:
        return EXIT_OK


if __name__ == "__main__":
    sys.exit(main())
