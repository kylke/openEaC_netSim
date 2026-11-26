---
status: accepted
---

# The ECU Manifest is netsim's format, written by the builds

Adding an ECU under test needed four facts: the ECU it plays, the network it implements, how to start it, and which socket is on which bus. openEaC has no file holding them (its adr/0008: "No ECU manifest"). The bus of each controller is in the Config Source (`implements(buses = {"Body": "CAN0"})`), which only openEaC's Config Generator can evaluate, since it uses the generator's built-ins. So the user had to give them on the command line (`--ecu Door --channel Body=…/door.can0.sock`), and a GUI would have asked the same of every customer.

## Decisions

- **One file per ECU Application, the ECU Manifest** (`spec/ecu-manifest.md`). Adding an ECU under test means picking that file. It is the only way to name one: `--ecu` and `--channel` are gone, and `--attach` connects to an ECU already running instead of starting it.
- **netsim owns the format; builds write the files.** openEaC's build is asked to write one next to each ECU Application, from what it already knows. A customer with another toolchain, emulator or bridge to real hardware writes one by hand. Since the format describes what netsim needs from any ECU, not something of openEaC's, the spec lives here. This is the reverse of the Bus Channel spec, which openEaC owns and netsim copies.
- **The command is an opaque argument list, run from the manifest's folder.** netsim knows nothing of emulators or containers: a build writes the command for its own environment (openEaC's container build wraps it in `tools/dev`).
- **Versioned and closed.** `format` is versioned and unknown values or fields are refused. `channels` is a list whose entries have a `kind`, so several buses work now and other kinds of channel (Ethernet) fit in a later format.
- **The manifest's network is a default.** A Simulation may play another network, such as the OEM's Network Description where the manifest names the supplier's Network Extension.

## Considered Options

- **Keep `--ecu` and `--channel`, add `--manifest` beside them**: two ways to name an ECU under test, and every later feature (the GUI, several ECUs under test, saved Simulations) would carry both.
- **netsim reads the Config Source**: it needs the Config Generator's built-ins, and only fits ECUs built by openEaC.
- **netsim scans a build folder** (run scripts, socket names) and asks for the rest: guesses at a build's conventions, and still asks the customer for the buses.
- **openEaC owns the format**: it would tie ECUs from other toolchains to openEaC's repository.

## Consequences

- Until openEaC writes manifests, they are written by hand (`examples/`).
- A CLI change that breaks scripts using `--ecu` and `--channel`. openEaC's Black-box Tests use the library (`Ecu`, `RestOfBus`), which is unchanged.
