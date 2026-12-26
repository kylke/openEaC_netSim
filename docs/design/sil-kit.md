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
| remote | never sent | flag `rtr`: the Simulation drops it |
| CAN FD, CAN XL | never sent | flags `fdf`, `xlf`: the Simulation drops it |

Sending never waits. SIL Kit queues the Frames for a tool that does not read, in netsim's memory and without a limit, and does not tell netsim: the writer's queue stays empty, so nothing is dropped, noted or counted.

SIL Kit's CAN takes a Frame as sent at once: it models no arbitration, bit rate or error.

netsim is not part of SIL Kit's virtual time: it takes no part in its lifecycle, and joins no time synchronization.

## Closing

Closing waits for a Frame being sent, then leaves the registry, which waits for a handler still running. No Frame is received after it.
