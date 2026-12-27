<!-- SPDX-License-Identifier: Apache-2.0 -->

---
status: accepted; amends 0004 (a third crate, `libloading` on the allowed list); its "Host time first" is amended by 0007
---

# Outside tools join a Simulation's buses through outside connections, SIL Kit first

A Simulation's buses are closed: only ECUs under test and the Rest of Bus are on them. Users want to put other programs there too: virtual ECUs of other companies, and simulation models with a CAN interface. [SIL Kit](https://github.com/vectorgrp/sil-kit) (Vector and Synopsys, MIT) is a library that such tools already use to share CAN buses. It carries raw Frames, matched by a bus name; it knows no Signals, ECUs or Rest of Bus. A real CAN bus is wanted later, and needs the same things from netsim.

## Decisions

- **netsim joins the SIL Kit bus itself.** It stays the only client of each Bus Channel, and its router carries Frames between the ECUs under test, the Rest of Bus and the outside tools. All of them see one bus, and so does the Trace.
- **The core knows outside connections, not SIL Kit.** An **outside connection** is a small interface of `netsim-core`: it receives Frames, sends Frames and reports problems. SIL Kit is its first kind, in a crate of its own, so `netsim-core`, which openEaC's Black-box Tests build, holds no SIL Kit code. A real CAN bus would be another kind.
- **The SIL Kit library is loaded only when a Simulation uses it**, from a SIL Kit the user installed. netsim calls its C API, whose binary interface SIL Kit promises to keep, and not its experimental functions. Release binaries neither contain nor need it. This adds `libloading` to ADR 0004's allowed list. The user starts SIL Kit's registry.
- **The user says what is shared.** Only the buses listed are shared, each under its own name unless another is given. The ECUs that outside tools play are listed too, and the Rest of Bus leaves them out. If their tool is missing or stops, they stay silent, as an ECU under test that ends does. netsim does not wait for them at the start.
- **It is set up in the Simulation file and on the command line.** The Simulation file gets a list of connections, each with a `kind`. The library's path is only an option: it is a matter of the machine, and a Simulation file is shared. The GUI shows outside Frames and keeps the connections of a file it saves, but does not edit them yet.
- **Outside Frames are Frames on the bus like any other.** They go to every ECU under test on it, and into the Trace with a third direction, `ext`: they have host time only, and no sender, since SIL Kit does not say which program sent a Frame. One that contradicts the network (an unknown id, a wrong length, a Frame of an ECU not played outside) is delivered and flagged. One that a Bus Channel cannot carry (CAN FD, a remote frame) is dropped, with a note and a count.
- **A missing library or registry stops the Simulation from starting.** After that, tools may join and leave: netsim notes it, and the Simulation runs on.
- **Host time first** (since then, [ADR 0007](0007-simulations-run-in-simulation-time.md) has netsim follow it in simulation time). netsim does not take part in SIL Kit's virtual time for now: nothing can step the emulators yet. Whether it will is open (#36, after the prototype #35), and would need ADR 0005 to be looked at again.
- **A Simulation needs an ECU under test or an outside connection**, no longer always an ECU under test. A shared bus is played even with no ECU under test on it. Without an ECU under test, the network must be given, and the Simulation runs until it is stopped.
- **Tested with and without SIL Kit.** The core's rules are tested with a fake outside connection. The SIL Kit crate is tested against the real library, at a fixed version and checksum in CI, where those tests must run; elsewhere they are skipped when it is not installed.

## Considered Options

- **A separate program between a Bus Channel and SIL Kit**: smaller, and a prototype of it worked with openEaC's Door. But a Bus Channel has one client, so using it would mean giving up the Trace and the Rest of Bus for that ECU.
- **Vector's SIL Kit adapter for QEMU**: it carries Ethernet and raw bytes, not CAN, and does not know the Bus Channel protocol.
- **Linking the SIL Kit library**: every build and every user would need it.
- **SIL Kit inside `netsim-core`**: less code at first, but openEaC would build it, and a real CAN bus would mean taking it out again.
- **Detecting which ECUs outside tools play**, from the Frames they send: both would send at first, and a mistake in a tool would silence the Rest of Bus instead of being flagged.
- **SIL Kit's network simulator interface**, to model arbitration and bus errors for every tool: experimental, and nothing needs it now.

## Consequences

- An outside tool cannot judge an ECU under test's timing: SIL Kit lets no sender set a Frame's time, so ECU time does not reach it. In the prototype, the Door's Frame sent every 100 ms of ECU time arrived 65 to 145 ms apart.
- A tool that uses SIL Kit's virtual time does not wait for netsim. Such a tool must be told to follow the host clock: Vector's FMU importer has `--time-sync-mode unsynchronized` for that, which is not its default.
- Only tools that send CAN Frames are reached. A simulation model that exchanges plain values needs something to put them in Signals, which netsim does not do.
- Readers of the Trace's JSON must accept the direction `ext`.
- Linux only, as the rest of netsim. Nothing is built or tested for tools on Windows.
