# SPDX-License-Identifier: Apache-2.0
"""netsim: the Bus Side of the Bus Channels of emulated ECUs.

Exit status: 0 when stopped (Ctrl-C, SIGTERM), or when every ECU under test
closed a Bus Channel or exited; 1 when an ECU under test cannot be started or
a Bus Channel cannot be reached; 2 on a usage, manifest, Simulation file or
network error; 3 when an ECU speaks a Bus Channel protocol version this tool
does not know."""
import argparse
import json
import os
import signal
import sys
import threading

import starlark

from .manifest import ManifestError
from .network import NetworkError, load_network
from .show import show_json, show_text
from .simulation import SetupEcu, SimulationError, SimulationSetup, load_setup

EXIT_OK, EXIT_CHANNEL, EXIT_USAGE, EXIT_PROTOCOL = 0, 1, 2, 3


class UsageError(Exception):
    pass


def _parser():
    network = argparse.ArgumentParser(add_help=False)
    network.add_argument(
        "--network", metavar="FILE", help="the OEM's Network Description (or a Network Extension of it), a .star file"
    )
    network.add_argument("--value", metavar="NAME", help="the network value the file defines (default: its only one)")

    running = argparse.ArgumentParser(add_help=False)
    running.add_argument("--connect-timeout", type=float, default=30.0, metavar="S", help="how long to wait for each socket (default 30 s)")
    running.add_argument("--format", choices=["text", "jsonl"], default="text", help="Trace format (default text)")
    running.add_argument("--quiet", action="store_true", help="do not print the Trace")

    ecus = argparse.ArgumentParser(add_help=False)
    ecus.add_argument(
        "--manifest",
        action="append",
        required=True,
        metavar="FILE",
        help="the ECU Manifest of an ECU under test (spec/ecu-manifest.md); repeat for several. "
        "Their network is used when --network is not given",
    )
    ecus.add_argument(
        "--attach", action="store_true", help="connect to the ECUs already running instead of starting them with their manifests' commands"
    )
    ecus.add_argument("--save", metavar="FILE", help="also save this Simulation as a Simulation file, for netsim run")

    parser = argparse.ArgumentParser(prog="netsim", description="The Bus Side of the CAN Bus Channels of emulated ECUs.")
    commands = parser.add_subparsers(dest="command", required=True, metavar="COMMAND")
    show = commands.add_parser("show", parents=[network], help="print a network: ECUs, buses, Frames and Signals")
    show.add_argument("--format", choices=["text", "json"], default="text")
    commands.add_parser(
        "rest-of-bus",
        parents=[network, ecus, running],
        help="run the ECUs under test, play every other ECU of the network around them, and print the Trace, until stopped",
    )
    commands.add_parser(
        "trace", parents=[network, ecus, running], help="run the ECUs under test and print each Frame they send, decoded, with its ECU time"
    )
    run = commands.add_parser("run", parents=[network, running], help="run a saved Simulation (spec/simulation-file.md)")
    run.add_argument("file", metavar="SIMULATION", help="a Simulation file (*.sim.json)")
    return parser


def _note(text):
    print(f"netsim: {text}", file=sys.stderr, flush=True)


def _setup(args):
    if args.command == "run":
        setup = load_setup(args.file)
    else:
        setup = SimulationSetup(
            tuple(SetupEcu(os.path.abspath(m), args.attach) for m in args.manifest), rest_of_bus=args.command == "rest-of-bus"
        )
    if args.network is not None:
        setup = setup.with_network(args.network, args.value)
    elif args.value is not None:
        raise UsageError("--value names a value of --network")
    if getattr(args, "save", None):
        setup.save(args.save)
        _note(f"saved the Simulation in {args.save}")
    return setup


def _printer(args):
    lock = threading.Lock()

    def listener(event):
        kind = event["type"]
        if kind == "trace":
            if args.quiet:
                return
            entry = event["entry"]
            line = json.dumps(entry) if args.format == "jsonl" else simulation.trace.text(entry)
            with lock:
                sys.stdout.write(line + "\n")
                sys.stdout.flush()
        elif kind == "note":
            _note(event["text"])
        elif kind == "console":
            with lock:
                print(f"{event['application']}| {event['line']}", file=sys.stderr, flush=True)

    simulation = None

    def bind(sim):
        nonlocal simulation
        simulation = sim
        return listener

    return bind


def _simulate(args):
    """Runs the Simulation until stopped, or until no ECU under test runs any more."""
    simulation = _setup(args).create(args.connect_timeout)
    network = simulation.network
    _note(f"network {network.name}: {', '.join(network.contributors)}")
    if simulation.rest_of_bus:
        covered = {c.bus for e in simulation.ecus for c in e.manifest.channels}
        for bus in network.buses:
            if bus not in covered:
                _note(f"bus {bus} has no channel in the ECU Manifests: its Frames are not played")
    simulation.subscribe(_printer(args)(simulation))
    stop = threading.Event()
    main_thread = threading.current_thread() is threading.main_thread()
    previous = signal.signal(signal.SIGTERM, lambda *_: (stop.set(), simulation.stop())) if main_thread else None
    try:
        simulation.start()
        while not stop.is_set() and not simulation.wait(0.05):
            pass
    except KeyboardInterrupt:
        pass
    finally:
        simulation.stop()
        if main_thread:
            signal.signal(signal.SIGTERM, previous)
    failures = {e.failure for e in simulation.ecus}
    if "protocol" in failures:
        return EXIT_PROTOCOL
    if "start" in failures:
        return EXIT_CHANNEL
    return EXIT_OK


def _run(args):
    if args.command == "show":
        if args.network is None:
            raise UsageError("show needs --network")
        try:
            network = load_network(args.network, args.value)
        except OSError as error:
            raise UsageError(f"{args.network}: {error.strerror}")
        except starlark.StarlarkError as error:
            raise UsageError(f"{args.network}: the network does not load:\n{error}")
        sys.stdout.write(show_json(network) if args.format == "json" else show_text(network))
        return EXIT_OK
    return _simulate(args)


def main(argv=None):
    args = _parser().parse_args(argv)
    try:
        return _run(args)
    except (UsageError, NetworkError, ManifestError, SimulationError) as error:
        _note(str(error))
        return EXIT_USAGE
    except KeyboardInterrupt:
        return EXIT_OK


if __name__ == "__main__":
    sys.exit(main())
