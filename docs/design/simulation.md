<!-- SPDX-License-Identifier: Apache-2.0 -->

# The Simulation

A **Simulation** is one run of netsim: a network, its ECUs under test (added from their ECU Manifests), the Rest of Bus played around them, and their Trace. It is the one core every front end drives. This page says what it is made of, how it starts and ends, and what it tells; [Simulation time](simulation-time.md) says how it runs, one Step after the other.

## The setup

What a Simulation is made of is a **setup**, which a Simulation file saves ([spec](../../spec/simulation-file.md)):

| Part | Meaning |
|---|---|
| ECUs under test | An ordered list. Each is the absolute path of its ECU Manifest, and `attach` (connect to the ECU already running instead of starting it; default false). |
| network file, value | The network to play. None: the network the ECU Manifests name. |
| Rest of Bus | Whether netsim plays the other ECUs (default true). False only traces. |
| outside connections | A list (default empty; a Simulation can have one). Each has a kind, the buses it shares (each with its name outside), the ECUs played outside, and the settings of its kind ([Outside connections](#outside-connections)). |

The size of a Step, the pace and the duration are not part of the setup: a Simulation file does not say them.

The command line makes a setup from its options (`rest-of-bus` with the Rest of Bus, `trace` without it, `run` from a file). The GUI edits one ([The GUI server](gui-server.md#the-workspace)).

### Making a Simulation from it

Making a Simulation reads and checks everything, in this order, and stops at the first error:

1. There is at least one ECU under test, or one outside connection ("a Simulation needs at least one ECU under test, or an outside connection").
2. Each ECU Manifest loads ([spec](../../spec/ecu-manifest.md)).
3. The network: the setup's, or else the one the manifests name. Manifests that name none are ignored. If none names one: "no network: give one, or ECU Manifests that name one". If they name different ones (file or value): "the ECU Manifests name different networks (door.star DOOR, body.star BODY): give the Simulation's".
4. The network loads ([Networks and Signals](networks.md)). A missing file, or a Starlark error, is reported with the file.
5. No ECU and no ECU Application is under test twice ("ECU `Door` is under test twice").
6. Each manifest's ECU is in the network, and so is each of its buses (naming what the network has).
7. Each outside connection shares at least one bus; its buses and ECUs are in the network; no bus is shared twice, and no two buses of a connection have the same name outside; no ECU is played outside twice, or both outside and under test. Errors start with `connections[<i>]: `.
8. netsim has each outside connection's kind, and that kind accepts its settings.
9. There is at most one outside connection: the Simulation [follows its clock](simulation-time.md#with-an-outside-connection), and can follow only one. (`check()` stops before 8; the GUI, to show a setup's problems, goes on with `check_kinds()`: 8 and 9.)
10. The size of a Step and the duration are [possible](simulation-time.md#its-times).

The new Simulation is `stopped`. An ECU under test whose manifest has no command is always attached to.

## States

The Simulation is `stopped`, then `starting`, `running`, `stopping`, and `stopped` again. Only a stopped Simulation can start; starting it again runs it anew (its time, consoles and ECU states start over).

Each ECU under test has a state:

```
stopped ──► starting ──► running ──► closed    (its step pipes closed)
                │            ├─────► exited    (its command ended)
                │            └─────► failed    (it spoke an unknown version, after a restart)
                └──────────────────► failed    (it could not start, or spoke an unknown version)
any of starting, running ──(the Simulation stops)──► stopped, reason "stopped"
```

With the state, an ECU under test reports:

| Field | Meaning |
|---|---|
| `reason` | Why it ended or failed (such as "exited with status 1", "its step pipes closed", "stopped"). |
| `failure` | When `failed`: `start` (it could not be started or reached) or `protocol` (an unknown version of the step protocol). |
| `frames_sent_by` | Who sends its Frames: `ecu` while it runs; `rest_of_bus` when it could not start and the Rest of Bus plays it; `null` when nobody does (it ended, or the Simulation is stopped). |
| `ended_mid_run` | It ran, then ended while the Simulation ran: its Frames stopped, as on a real bus where it died. |

## Starting

First, the outside connection is opened, if there is one. If it cannot be, a note says why, no ECU is started, the Simulation is `stopped` again, and `start()` fails.

`start()` returns once every ECU under test has been started, attached to, or has failed. Each one is handled **in the setup's order**, one after the other:

### An ECU started from its command

1. Note "starting `<command>`".
2. Run the command from the manifest's folder, with stdin closed and stdout and stderr together as its console. Each line of it is a `console` event, and the Simulation keeps its last 200 lines (`console(application)`).
3. Reach it through its step pipes, and wait for its hello ([Reaching an ECU](simulation-time.md#reaching-an-ecu)).
4. Note "step protocol version 1, CAN controllers 0": it is `running`, and its `frames_sent_by` is `ecu`.

On a failure, stop what was started (as when stopping, below), note why, and mark it `failed`: "cannot start: <error>" when the command could not run, "cannot reach it through its step pipes: <error>" (failure `start`), or the protocol error (failure `protocol`).

### An ECU attached to

As above, without a command to run. If it is attached to because its manifest has no command (not because it was asked), the first note is "the manifest has no command: attaching to the running ECU"; the last one says where it stood: "joined at 12.345010 s of its clock: step protocol version 1, CAN controllers 0".

### The Rest of Bus

After all ECUs under test, when the setup plays the Rest of Bus:

- A bus is **played** only when at least one ECU under test runs on it, or an outside connection shares it. For each other bus, note "bus Chassis has no ECU under test running: its Frames are not played".
- The Rest of Bus plays every ECU of the network except those under test **that run** and those played outside. So an ECU under test that could not start is played like any other ECU, on the played buses. When one of its buses is played, its `frames_sent_by` becomes `rest_of_bus`, with the note "not running: the Rest of Bus plays ECU Door".
- Which Frames it sends, and when: [The Rest of Bus](rest-of-bus.md).

Then the Simulation is `running`, and its [clock](simulation-time.md#the-clock) starts.

A `stop()` (or `abort()`) during `start()` makes it give up: no further ECU is started, a connection being retried stops, and a command still starting is sent `SIGTERM`. An outside connection being opened is not interrupted: `stop()` waits for it, and no other is opened.

## Outside connections

An outside connection shares some buses of the Simulation with programs or hardware outside it ([ADR 0006](../../adr/0006-outside-tools-join-buses-through-outside-connections.md)). The core knows only what every **kind** of connection does: open, send a Frame, receive one, tell a note, close. Each kind is a crate of its own, and the front end gives the Simulation those it has: `silkit`, which [The SIL Kit connection](sil-kit.md) describes.

- **To the outside:** everything on a shared bus, from the ECUs under test and the Rest of Bus. When a Frame cannot be sent, the first time is noted ("silkit: bus Body: cannot send: …").
- **From the outside:** a Frame goes to every ECU under test on its bus, and into the Trace as `ext`. It is never sent back outside. One that contradicts the network is delivered all the same, and [flagged in the Trace](trace.md#problems).
- **What netsim does not simulate** is dropped: a CAN FD frame (or any with more than 8 bytes), a remote frame, an id out of range. The first of each on a bus is noted ("silkit: bus Body: dropped a CAN FD frame, which netsim does not simulate (later ones are only counted)"), and their number when the connection closes ("silkit: bus Body: 12 dropped: a CAN FD frame, …").
- **ECUs played outside** are never played by the Rest of Bus. When their tool is missing or stops, they are silent. They are silent on the buses their connection does not share too; for each of these that is played and that they send on, a note says so ("silkit: Bcm is not played on bus Chassis, which silkit does not share").
- When it opens, notes say what it shares: "silkit: sharing bus Body as CAN1", "silkit: played outside: Bcm".

The connection has a clock of its own, which the outside tools share, and the Simulation [follows it](simulation-time.md#with-an-outside-connection).

An outside connection does not keep a Simulation with ECUs under test running: it ends with the last of them, as without a connection. A Simulation without any ECU under test, which only a connection allows, plays the Rest of Bus for the outside and runs until it is stopped, or for its duration. Its network must be given, since no ECU Manifest names one.

## Ending

An ECU under test ends when its step pipes close: the emulator is gone.

- netsim started it, and its command exits within 0.5 s: it is `exited` ("exited with status N").
- Otherwise it is `closed` ("its step pipes closed").
- It says a hello of an unknown version in mid-run: it is `failed`, failure `protocol`.

An ECU under test that ends is released: its command is stopped (if still running), and its pipes are closed. Its `frames_sent_by` becomes `null` and `ended_mid_run` true: **the Rest of Bus does not take it over**, since it was built at start. When other ECUs under test still run, the note says so: "door: exited with status 0: its Frames are no longer sent (the Rest of Bus does not take over an ECU under test that ends)" (the part in parentheses only when the Rest of Bus is played). When it was the last one, the note is only the reason.

The Simulation has **ended** once no ECU under test runs any more (each is stopped, closed, exited or failed); one that has none ends only when stopped. It has ended too at its duration, and when the outside ends the run. `wait(timeout)` returns true then. The command line and the GUI both stop the Simulation once it has ended.

## Stopping

`stop()` first aborts a `start()` in progress (above), then, once that has returned:

1. The Simulation is `stopping`.
2. The clock stops, without waiting for an ECU to finish its Step.
3. Each ECU under test `starting` or `running` is released and becomes `stopped`, reason "stopped". Each that was played by the Rest of Bus has its `frames_sent_by` cleared (and an `ecu` event says so).
4. The outside connections are closed.
5. The Simulation is `stopped`, and it has ended.

Stopping a started ECU sends its command `SIGTERM`, again after 0.5 s, 1 s, 2 s, 4 s and 8 s (a container that is still starting loses it; a shell that cleans up begins again with each), then `SIGKILL` if it has not exited after 10 s. `stop()` on a stopped Simulation does nothing. `abort()` alone only asks: it does not wait and emits nothing, and `stop()` must follow it. It takes locks, so a signal handler must not call it: the command line's handler sets a flag, and a thread that reads it calls `abort()`.

## Events

A subscriber (`subscribe(capacity)`, then `unsubscribe(id)`) gets each event through a bounded channel of `capacity` events, emitted on the thread that caused it. When a subscriber's channel is full, the Simulation waits until there is room; once it is asked to stop, for at most 1 s in all: a subscriber then loses what does not fit, and gets one `lagged` event with the count lost once there is room. Each event is written as a JSON object (`Event::to_json`):

| `type` | Fields | When |
|---|---|---|
| `simulation` | `state` | The Simulation changes state. |
| `ecu` | the ECU under test's info (below) | One changes state, or who sends its Frames changes. |
| `trace` | `entry`: a [Trace entry](trace.md) | Each Frame: `rx` from an ECU under test, `tx` from the Rest of Bus, `ext` from outside. |
| `console` | `application`, `line` | Each line of a started ECU under test's console. |
| `note` | `application` (or `null`), `text` | What the person running it should know. The text starts with `<application>: ` when it is about one ECU under test. |
| `lagged` | `count` | This subscriber lost `count` events: it was behind when the Simulation stopped. Only that subscriber gets it. |

An ECU under test's info: `application`, `ecu`, `manifest` (absolute path), `attach`, `buses` (its channels' buses, in order), `state`, `reason`, `failure`, `frames_sent_by`, `ended_mid_run`.

A Simulation's info: `state`, `network` (`name`, `contributors`, `buses`), `rest_of_bus` and `ecus` (each one's info).

## Constants

| Constant | Value | Use |
|---|---|---|
| connect timeout | 30 s (option) | How long an ECU may take to say its hello on its step pipes. |
| console kept | 200 lines | What the Simulation keeps of each started ECU's console. |
| note of a wait | 1 s | How long the Simulation waits for an ECU's Step, or for the outside tools, before a note says so. |
| exit grace | 0.5 s | How long an ECU whose pipes closed has for its command to exit, to report `exited`. |
| stop grace | 10 s | `SIGTERM` to `SIGKILL`. |
| stop patience | 1 s | How long a stopped Simulation still waits for its subscribers. |
