# SPDX-License-Identifier: Apache-2.0
"""netsim: the Bus Side of the Bus Channels of emulated ECUs.

Exit status: 0 when stopped (Ctrl-C, SIGTERM) or when the ECU closes a Bus
Channel; 1 when a Bus Channel cannot be reached; 2 on a usage or network error;
3 when the ECU speaks a Bus Channel protocol version this tool does not know."""
import argparse
import signal
import sys
import threading
import time

import starlark

from .channel import BusChannel, ProtocolError
from .network import NetworkError, load_network
from .rest_of_bus import RestOfBus
from .show import show_json, show_text
from .trace import Trace

EXIT_OK, EXIT_CHANNEL, EXIT_USAGE, EXIT_PROTOCOL = 0, 1, 2, 3
START_S = 1.0  # how long a channel may stay silent at start, then how long its hello request may wait


class UsageError(Exception):
    pass


def _channel(text):
    bus, sep, path = text.partition("=")
    if not sep or not bus or not path:
        raise argparse.ArgumentTypeError(f"expected <Bus>=<socket path>, got {text!r}")
    return bus, path


def _parser():
    network = argparse.ArgumentParser(add_help=False)
    network.add_argument(
        "--network", required=True, metavar="FILE", help="the OEM's Network Description (or a Network Extension of it), a .star file"
    )
    network.add_argument("--value", metavar="NAME", help="the network value the file defines (default: its only one)")

    channels = argparse.ArgumentParser(add_help=False)
    channels.add_argument(
        "--channel",
        action="append",
        required=True,
        type=_channel,
        metavar="BUS=SOCKET",
        help="a Bus Channel: the bus it carries and its Unix socket; repeat in the order of the ECU's controllers",
    )
    channels.add_argument("--connect-timeout", type=float, default=30.0, metavar="S", help="how long to wait for each socket (default 30 s)")
    channels.add_argument("--format", choices=["text", "jsonl"], default="text", help="Trace format (default text)")

    parser = argparse.ArgumentParser(prog="netsim", description="The Bus Side of the CAN Bus Channels of emulated ECUs.")
    commands = parser.add_subparsers(dest="command", required=True, metavar="COMMAND")
    show = commands.add_parser("show", parents=[network], help="print a network: ECUs, buses, Frames and Signals")
    show.add_argument("--format", choices=["text", "json"], default="text")
    rob = commands.add_parser(
        "rest-of-bus",
        parents=[network, channels],
        help="play every other ECU of the network on Bus Channels, and print the Trace, until stopped",
    )
    rob.add_argument("--ecu", required=True, help="the ECU under test (played by the ECU Application on these channels)")
    rob.add_argument("--quiet", action="store_true", help="do not print the Trace")
    commands.add_parser("trace", parents=[network, channels], help="print each Frame the ECU sends, decoded, with its ECU time")
    return parser


def _note(text):
    print(f"netsim: {text}", file=sys.stderr, flush=True)


def _load(args):
    try:
        return load_network(args.network, args.value)
    except OSError as error:
        raise UsageError(f"{args.network}: {error.strerror}")


def _check_channels(network, channels):
    seen = set()
    for bus, _ in channels:
        if bus not in network.buses:
            raise UsageError(f"unknown bus `{bus}` (the network has {', '.join(network.buses)})")
        if bus in seen:
            raise UsageError(f"bus `{bus}` is given two channels")
        seen.add(bus)


def _session(args, network, ecu=None, quiet=False):
    """Connects the channels, plays the Rest of Bus (when ecu is given) and
    prints the Trace, until stopped or a channel closes."""
    stop = threading.Event()
    main_thread = threading.current_thread() is threading.main_thread()
    previous = signal.signal(signal.SIGTERM, lambda *_: stop.set()) if main_thread else None
    connected = {}
    rest = None
    trace = None if quiet else Trace(network, format=args.format, ecu=ecu)
    try:
        for bus, path in args.channel:
            listeners = {}
            if trace is not None:
                listeners = {
                    "on_received": lambda frame, bus=bus: trace.received(bus, frame),
                    "on_sent": lambda frame, bus=bus: trace.sent(bus, frame),
                }
            try:
                connected[bus] = BusChannel(path, args.connect_timeout, **listeners)
            except OSError as error:
                _note(f"Bus Channel {bus}: cannot connect to {path}: {error.strerror or error}")
                return EXIT_CHANNEL
        for bus, channel in connected.items():
            how = channel.start(timeout=START_S)
            if how == "hello":
                _note(f"Bus Channel {bus}: controller {channel.hello[1]}, protocol version {channel.hello[0]}")
                continue
            if how == "closed":
                continue  # reported below, as any channel that closes
            # A silent channel may be an ECU slower to start than the timeout: its
            # hello then answers the request as well, so say only what is known.
            joined = "joined a running ECU" if how == "running" else f"nothing within {START_S:g} s, asked for a hello"
            if channel.wait_hello(timeout=START_S):
                _note(f"Bus Channel {bus}: {joined}: controller {channel.hello[1]}, protocol version {channel.hello[0]}")
            elif channel.error is None:
                _note(f"Bus Channel {bus}: {joined}, no hello: assuming protocol version 1")
        if trace is not None:
            trace.start = time.monotonic()  # host time of tx lines: from when the channels started
        if ecu is not None:
            rest = RestOfBus(network, ecu, connected).start()
        try:
            while not stop.is_set():
                for bus, channel in connected.items():
                    if channel.closed.is_set():
                        if channel.error is not None:
                            raise channel.error
                        _note(f"Bus Channel {bus} closed")
                        return EXIT_OK
                stop.wait(0.05)
        except KeyboardInterrupt:
            pass
        return EXIT_OK
    finally:
        if rest is not None:
            rest.stop()
        for channel in connected.values():
            channel.close()
        if main_thread:
            signal.signal(signal.SIGTERM, previous)


def _run(args):
    network = _load(args)
    if args.command == "show":
        sys.stdout.write(show_json(network) if args.format == "json" else show_text(network))
        return EXIT_OK
    _check_channels(network, args.channel)
    _note(f"network {network.name}: {', '.join(network.contributors)}")
    if args.command == "trace":
        return _session(args, network)
    if args.ecu not in network.ecus:
        raise UsageError(f"unknown ECU `{args.ecu}` (the network has {', '.join(network.ecus)})")
    given = {bus for bus, _ in args.channel}
    for bus in network.buses:
        if bus not in given:
            _note(f"bus {bus} has no --channel: its Frames are not played")
    return _session(args, network, ecu=args.ecu, quiet=args.quiet)


def main(argv=None):
    args = _parser().parse_args(argv)
    try:
        return _run(args)
    except (UsageError, NetworkError) as error:
        _note(str(error))
        return EXIT_USAGE
    except starlark.StarlarkError as error:
        _note(f"{args.network}: the network does not load:\n{error}")
        return EXIT_USAGE
    except ProtocolError as error:
        _note(str(error))
        return EXIT_PROTOCOL
    except KeyboardInterrupt:
        return EXIT_OK


if __name__ == "__main__":
    sys.exit(main())
