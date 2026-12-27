<!-- SPDX-License-Identifier: Apache-2.0 -->

---
status: accepted; amends 0006 ("Host time first"); built in steps, now complete: host time is gone, with the Bus Channels and the counting of lost Frames
---

# Simulations run in simulation time

netsim schedules the Rest of Bus in **host time**, the clock of the computer it runs on, and each ECU under test runs on a clock of its own that tries to keep up. When the computer is too slow or busy, Frames are lost and ECUs fall behind each other. No two runs are the same, a test takes as long as the time it simulates, and a tool that uses SIL Kit's virtual time cannot wait for netsim.

**Simulation time** is one clock for the whole Simulation: the ECUs under test, the Rest of Bus and the Trace. It moves on only when every ECU under test has finished its step. The goals, in this order: repeatable runs, faster tests, no lost Frames on a slow computer, and outside tools that use SIL Kit's virtual time.

## Decisions

- **netsim drives the ECUs with openEaC's step protocol** (its adr/0013): it gives each ECU its Frames and lets it run until time T; the ECU answers when it is done, with the Frames it sent. An ECU stands still between steps, on an unmodified QEMU.
- **netsim owns the clock, unless SIL Kit does.** When a Simulation has a SIL Kit connection, SIL Kit's shared clock leads and netsim follows it. All start together, when SIL Kit's system controller has seen every program it was given. A tool without the shared clock is let in, with a note.
- **At most real time, or as fast as possible.** On the command line and in tests a Simulation runs as fast as the computer can. In the GUI it runs at most at real time. Either can be changed at any moment while it runs, without changing its result.
- **Host time goes in the end.** Simulation time first comes next to it, chosen by a command-line option; the Simulation file has no field for it. It becomes the default once openEaC's Door and all its Black-box Tests run on it and an ordinary laptop keeps up with real time. Host time is then removed, after checking that an outside tool without virtual time works with a Simulation that runs at most at real time. The computer's clock then only sets the pace.
- **Steps of 1 ms**, unless the Simulation asks for another size. A Frame from one ECU reaches the others in the next step.
- **An ECU that cannot be stepped stops the Simulation from starting**, and netsim names it.
- **netsim waits for ever.** An ECU stopped at a breakpoint stops the whole Simulation; after 1 s netsim notes which ECU it waits for. If an ECU's emulator ends, the others go on without it. If netsim ends, the ECUs stand still and another netsim can take over.
- **One time in the Trace.** Every Frame has its simulation time: for an ECU's Frame, the moment it was sent, not the end of the step. ECU time stays as a detail.
- **netsim still judges no timing** (ADR 0005). It decides when an ECU may run, never whether an ECU's periods and timeouts are good: whoever tests the ECU does.

## Considered Options

- **Keep host time for good, next to simulation time**: two ways to run everything, to build and to test. Host time does nothing that simulation time at most at real time does not. A real CAN bus, later, is paced too.
- **Let a slow ECU fall behind, with a warning**: runs would not be repeatable, which is the first goal.
- **A time limit for an ECU that does not answer**: netsim cannot tell a breakpoint from a crash, but it sees when an emulator ends.
- **netsim starts SIL Kit's clock by itself** (its "autonomous" mode), without a system controller: tools would join at another time in every run, and SIL Kit aborts the run when a tool made to start with others joins late.
- **Refuse a tool without the shared clock**: every run would be repeatable, but such a tool would have no way in once host time is gone.
- **A field in the Simulation file**: it would have to be removed again with host time, and files are shared.

## Consequences

- It is built in steps, each its own pull request: openEaC's protocol and CAN driver; netsim's core and command line; openEaC's Black-box Tests; the GUI; SIL Kit's clock; and the switch of the default and the removal of host time.
- How much faster than real time a Simulation runs depends on the computer, the number of ECUs and the step size. The report of the prototype (#35) has figures.
- SIL Kit does not promise whether a message with time T arrives before or after the step that starts at T, so netsim always counts it for the step after. Runs with tools that follow the shared clock from the start are then as repeatable as the tools are.
- The Trace's JSON, the library's API and the GUI change when their step is built, and their documents with them.
