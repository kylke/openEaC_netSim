<!-- SPDX-License-Identifier: Apache-2.0 -->

---
status: accepted; since 0007, netsim schedules the Rest of Bus in simulation time
---

# netsim judges no timing

netsim measured how late the Rest of Bus's periodic sends went out, and how many it skipped, on the host's monotonic clock. It reported them as notes ("Rest of Bus: behind real time", "on time again"), a `timing` event every second, and a status line in the GUI. Nothing else used them: openEaC's Black-box Tests judge an ECU's timing in its ECU time, and `bench/` measures netsim's periods by itself.

The figures said nothing of what an ECU under test sees. openEaC runs ECU Applications with `-icount shift=auto,sleep=on` (its adr/0008): ECU time follows the instructions executed, and a loaded host slows the emulator too, by an amount netsim cannot see. A Rest of Bus "behind real time" in host time may be on period in ECU time, and one "on time" may not be. Over a vcan socket, other tools on the bus have clocks of their own. "Real time" had no meaning netsim could check.

## Decisions

- **netsim judges no timing**, neither the Rest of Bus's nor an ECU under test's. It schedules the Rest of Bus in host time and shows each Frame's ECU time in the Trace, as data.
- **The skipping stays.** A Rest of Bus more than a period behind skips the sends it missed rather than sending them as a burst: that is how a sender behaves, not a judgement. It is not counted or reported.
- **An ECU's periods and timeouts are judged in ECU time** by whoever tests it (openEaC's Black-box Tests), and its real timing on hardware.
- **Lost Frames stay reported.** The Frames dropped to an ECU under test that does not read are counted: that is a count of Frames, whatever the clocks say.

## Considered Options

- **Keep the reporting**: precise only in host time, it warned when the ECU saw nothing wrong and stayed quiet when it did, and cost an event, three notes, a GUI line and their tests and docs.
- **Keep one note, without figures** ("behind real time"): the same false claim, shorter.
- **Compare host time with ECU time**: the protocol gives the bus side no bus time, and the ECU time of a Frame says when it was written, not when the ECU expected it.

## Consequences

- `netsim-core` 0.2.0 drops `Event::Timing`, `Timing`, `SimulationInfo::timing`, `RestOfBus::skipped()` and `RestOfBus::take_lateness()`. openEaC uses none of them.
- A host too slow for a Simulation shows only as Frames missing from the Trace, and in the ECUs' own timing.
- `bench/` still measures the Rest of Bus's period error, in host time: how precisely netsim schedules its own sends.
