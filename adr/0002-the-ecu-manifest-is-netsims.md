<!-- SPDX-License-Identifier: Apache-2.0 -->

---
status: accepted; openEaC writes its manifests by hand, not from its build (see Amendment); it names step pipes, not sockets, since 0007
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

- Until openEaC writes manifests, they are written by hand (`examples/`). See the Amendment.
- A CLI change that breaks scripts using `--ecu` and `--channel`. openEaC's Black-box Tests use the library (`Ecu`, `RestOfBus`), which is unchanged.

## Amendment: openEaC's manifests are written by hand

openEaC did not make its build write manifests (its adr/0008, "No generated ECU manifest"). Neither its Config Generator nor a Module Generator writes project files: a Module Generator writes only its own Module's Config. So each ECU Application keeps one manifest per build, written by hand next to its Config Source (`testbed/apps/door/door.ecu.json`, and `door.host.ecu.json` for a Host Run). They repeat `implements` and the Target's socket names, and openEaC's tests check them against the Door.

Nothing changes for netsim or the format. A manifest is still the only way to name an ECU under test, and a build may still write one. "Builds write the files" above now reads "the files are written by hand, or by a build".
