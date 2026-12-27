<!-- SPDX-License-Identifier: Apache-2.0 -->

# The SIL Kit connection

The outside connection of kind `silkit` ([Outside connections](simulation.md#outside-connections), [ADR 0006](../../adr/0006-outside-tools-join-buses-through-outside-connections.md)) puts netsim on CAN buses of [SIL Kit](https://github.com/vectorgrp/sil-kit). It is the crate `netsim-silkit`. [Sharing buses through SIL Kit](../user/sil-kit.md) says how it is used.

## The library

Opening the connection loads the library: the path given, or `libSilKit.so` from the system's library folders. It must say it is version 5, and have each function netsim uses; otherwise the connection does not open. netsim uses SIL Kit's C API, and none of its experimental functions. The library is never unloaded.

SIL Kit's own log is turned off: by default it goes to stdout, where the Trace goes. Its errors reach the user as netsim's notes.

## Opening

1. Load the library.
2. Join the registry (`registry`) under a name (`name`). SIL Kit decides how long it tries: at once an error when nothing listens there. A name already taken is an error too. A registry may take a moment to notice that netsim left: within 1 s of leaving one (a Simulation started again at once), an error is retried every 20 ms. Joining cannot be interrupted: with a registry that accepts and never answers, it fails after 5 s, and a `stop()` waits for that.
3. Note "SIL Kit 5.0.9: joined silkit://localhost:8500 as netsim".
4. For each shared bus, in order: a CAN controller (`CAN0`, `CAN1`, …) on the SIL Kit network of the bus's name outside, with a handler for the Frames others send, then started.
5. Ask to be told of the programs that join and leave: each is a note, "Bcm joined SIL Kit", "Bcm left SIL Kit". These are all the programs of that registry, on netsim's buses or not.

An error at any step leaves what was joined.

## Frames

| Of a Frame | To the outside | From the outside |
|---|---|---|
| id | as it is | as it is |
| 29-bit id | flag `ide` | flag `ide` |
| data | as it is, its length as `dlc` | as it is |
| ECU time | lost: SIL Kit's senders set no time | none |
| simulation time | the start of the step it is sent in, set by SIL Kit | the start of the step of its sender; when that does not follow virtual time, of netsim's step in which it arrived |
| remote | never sent | flag `rtr`: the Simulation drops it |
| CAN FD, CAN XL | never sent | flags `fdf`, `xlf`: the Simulation drops it |

Sending never waits. SIL Kit queues the Frames for a tool that does not read, in netsim's memory and without a limit, and does not tell netsim: the writer's queue stays empty, so nothing is dropped, noted or counted.

SIL Kit's CAN takes a Frame as sent at once: it models no arbitration, bit rate or error.

## In simulation time

In host time, netsim takes no part in SIL Kit's lifecycle, and joins no time synchronization. In [simulation time](simulation-time.md#with-an-outside-connection), it follows SIL Kit's virtual time: it has a lifecycle in the mode **coordinated**, and a time synchronization service whose step is the Simulation's Step. Other participants may have other step sizes: SIL Kit lets each one go on as soon as nobody is behind it.

**The start.** netsim starts its lifecycle once it has joined its buses, before the ECUs under test start. The first step comes when all the participants that SIL Kit's system controller names are there, netsim among them. If it has not come after 1 s, a note says what is missing, with the command to run:

- "silkit: waiting for SIL Kit's system controller, which starts all together: give it netsim and the name of every tool that follows the shared clock, as in: sil-kit-system-controller --connect-uri silkit://localhost:8500 netsim Bcm" (with the names of the programs that have joined);
- "silkit: waiting for the programs that SIL Kit's system controller names: all start together", when a `SystemController` has joined.

The other mode, autonomous, would need no controller. But each tool would join at another time in every run, and SIL Kit aborts the run when a coordinated tool, the usual kind, joins one that already runs.

**A step.** Its steps are all of one size: netsim's configuration opts out of SIL Kit's experimental steps of changing sizes, which a tool could otherwise switch on for everybody. Should SIL Kit grant another step all the same, the run cannot go on.

SIL Kit's handler for a step (the one it calls "async") only wakes the clock's thread, which runs the ECUs and then completes the step. Meanwhile SIL Kit goes on receiving. SIL Kit promises that at the step of T, all that was sent in the steps before T has arrived.

**A tool that does not follow the clock** is let in, and named: "silkit: Bcm does not follow SIL Kit's shared clock: its Frames count when they arrive, so runs with it are not repeatable, and it needs the Simulation to run at real time". The note comes 1 s after it joined (or after the start), or when the run ends. netsim knows it by its missing lifecycle. SIL Kit tells of no participant whether it has a time synchronization, but through an experimental function: a tool with a lifecycle and without virtual time is not noted. One with a lifecycle that SIL Kit does not let in (it came too late, or the controller was not given its name) is noted with SIL Kit's reason: "silkit: Bcm does not take part in the run (…)".

**The end.** When the Simulation ends or is stopped, netsim stops its lifecycle, and SIL Kit then stops every coordinated participant; netsim leaves once SIL Kit has told them that it ended, or after at most 2 s. When another participant stops the run, the Simulation has ended. When SIL Kit aborts it, or a participant it needs is lost or reports an error (SIL Kit then grants nobody a step any more), it cannot go on: "silkit: the run cannot go on, at 12.345000 s: Bcm was lost or reported an error, and all must start again together". So it is before the first step, and when the controller was given other names but not netsim's.

## Closing

Closing waits for a Frame being sent, then leaves the registry, which waits for a handler still running. No Frame is received after it.
