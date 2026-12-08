<!-- SPDX-License-Identifier: Apache-2.0 -->

# The Simulation

A **Simulation** is one run of netsim: a network, its ECUs under test (added from their ECU Manifests), the Rest of Bus played around them, and their Trace. It is the one core every front end drives. This page defines it completely.

## The setup

What a Simulation is made of is a **setup**, which a Simulation file saves ([spec](../../spec/simulation-file.md)):

| Part | Meaning |
|---|---|
| ECUs under test | An ordered list. Each is the absolute path of its ECU Manifest, and `attach` (connect to the ECU already running instead of starting it; default false). |
| network file, value | The network to play. None: the network the ECU Manifests name. |
| Rest of Bus | Whether netsim plays the other ECUs (default true). False only traces. |

The command line makes a setup from its options (`rest-of-bus` with the Rest of Bus, `trace` without it, `run` from a file). The GUI edits one ([The GUI server](gui-server.md#the-workspace)).

### Making a Simulation from it

Making a Simulation reads and checks everything, in this order, and stops at the first error:

1. There is at least one ECU under test ("a Simulation needs at least one ECU under test").
2. Each ECU Manifest loads ([spec](../../spec/ecu-manifest.md)).
3. The network: the setup's, or else the one the manifests name. Manifests that name none are ignored. If none names one: "no network: give one, or ECU Manifests that name one". If they name different ones (file or value): "the ECU Manifests name different networks (door.star DOOR, body.star BODY): give the Simulation's".
4. The network loads ([Networks and Signals](networks.md)). A missing file, or a Starlark error, is reported with the file.
5. No ECU and no ECU Application is under test twice ("ECU `Door` is under test twice").
6. Each manifest's ECU is in the network, and so is each of its buses (naming what the network has).

The new Simulation is `stopped`. An ECU under test whose manifest has no command is always attached to.

## States

The Simulation is `stopped`, then `starting`, `running`, `stopping`, and `stopped` again. Only a stopped Simulation can start; starting it again runs it anew (its Trace's clock, consoles and ECU states start over).

Each ECU under test has a state:

```
stopped ──► starting ──► running ──► closed    (one of its Bus Channels closed)
                │            ├─────► exited    (its command ended)
                │            └─────► failed    (it broke the protocol)
                └──────────────────► failed    (it could not start, or spoke an unknown version)
any of starting, running ──(the Simulation stops)──► stopped, reason "stopped"
```

With the state, an ECU under test reports:

| Field | Meaning |
|---|---|
| `reason` | Why it ended or failed (such as "exited with status 1", "Bus Channel Body closed", "stopped"). |
| `failure` | When `failed`: `start` (it could not be started or reached) or `protocol` (an unknown version, or no hello first). |
| `frames_sent_by` | Who sends its Frames: `ecu` while it runs; `rest_of_bus` when it could not start and the Rest of Bus plays it; `null` when nobody does (it ended, or the Simulation is stopped). |
| `ended_mid_run` | It ran, then ended while the Simulation ran: its Frames stopped, as on a real bus where it died. |
| `dropped` | Per bus (its channels' buses, in order): the Frames dropped to it since the Simulation started, because it did not read them ([The router of each bus](#the-router-of-each-bus)). |

## Starting

`start()` returns once every ECU under test has been started, attached to, or has failed. Each one is handled **in the setup's order**, one after the other:

### An ECU started from its command

1. Note "starting `<command>`".
2. Remove any file at its channels' socket paths, then run the command from the manifest's folder, with stdin closed and stdout and stderr together as its console. Each line of it is a `console` event, and the Simulation keeps its last 200 lines (`console(application)`).
3. Connect its channels in order ([Connecting](bus-channel-client.md#connecting)): until each accepts, the connect timeout passes, or the command exits.
4. Wait for each channel's hello (5 s each); note "Bus Channel Body: controller 0, protocol version 2" for each.
5. On any failure, stop what was started (as when stopping, below), note why, and mark it `failed`: "cannot start: <error>" when the command could not run, "cannot connect to its Bus Channels: <error>" (failure `start`), or the protocol error (failure `protocol`).

### An ECU attached to

1. If it is attached because its manifest has no command (not because it was asked), note "the manifest has no command: attaching to the running ECU".
2. Connect each channel in order, until it accepts, the connect timeout passes, or the Simulation is stopped. A failure is "Bus Channel Body: cannot connect to <socket>: <error>" (failure `start`).
3. Wait 1 s for each channel to start ([How a channel starts](bus-channel-client.md#how-a-channel-starts)), then note what is known:
   - `hello`: "Bus Channel Body: controller 0, protocol version 2";
   - `running` or `silent`: wait up to 1 s more for the hello its request asked for, then "Bus Channel Body: joined a running ECU: controller 0, protocol version 2" (or "nothing within 1 s, asked for a hello: …"), or, with no hello, "…, no hello: assuming protocol version 1";
   - `closed`: nothing; it is reported as a channel that closed, once running.

Once its channels work, it is attached to the router of each of its buses, its `frames_sent_by` becomes `ecu`, and it is `running`.

### The Rest of Bus

After all ECUs under test, when the setup plays the Rest of Bus:

- A bus is **played** only when at least one ECU under test runs on it. For each other bus, note "bus Chassis has no ECU under test running: its Frames are not played".
- The Rest of Bus plays every ECU of the network except those under test **that run**. So an ECU under test that could not start is played like any other ECU, on the played buses. When one of its buses is played, its `frames_sent_by` becomes `rest_of_bus`, with the note "not running: the Rest of Bus plays ECU Door".
- The Rest of Bus starts: [The Rest of Bus](rest-of-bus.md).

Then the watcher starts, and the Simulation is `running`.

A `stop()` (or `abort()`) during `start()` makes it give up: no further ECU is started, a connection being retried stops, and a command still starting is sent `SIGTERM`.

## The router of each bus

Each bus of the network has a router. It holds one **writer** per ECU under test running on that bus. A writer sends to its ECU on a thread of its own, from a queue of at most **1000** Frames:

- **A Frame an ECU under test sends** (on the channel's reader thread) goes to the writers of the **other** ECUs under test on that bus, then into the Trace as `rx`, with the sending ECU.
- **A Frame of the Rest of Bus** goes to the writers of **every** ECU under test on its bus, and once into the Trace as `tx`. It is sent only when at least one ECU under test is on that bus. The router's send never blocks and never raises.
- **When a queue is full**, later Frames for that ECU are dropped and counted (its info's `dropped`), with one note: "door: Bus Channel Body: not reading: Frames to it are dropped". Once its queue has emptied again: "door: Bus Channel Body: reading again: 1234 Frames dropped over 3.2 s" (the Frames dropped since the first note, and the time since it). When it stops or ends before: "door: Bus Channel Body: stopped while not reading: …", the same count and time. An ECU that stops reading (paused in a debugger), or that a busy host lets fall behind, thus delays only itself; the Trace still lists every Frame sent on the bus ([Keeping up with real time](#keeping-up-with-real-time)).
- A write error ends that writer quietly: the watcher reports the ECU's end.
- A writer writes all the Frames waiting for it (at most 64) in one go: under load, fewer system calls and wake-ups, with the same order and the same Frames.

## Keeping up with real time

netsim runs in real time: the Rest of Bus and the routers follow the host clock, and every ECU under test runs on its own. A host too slow for all of them, or an ECU paused in a debugger, loses Frames. netsim says so:

| Where | What is lost | What says it |
|---|---|---|
| netsim → an ECU under test that does not read | Frames to it, once 1000 wait ([The router of each bus](#the-router-of-each-bus)) | its notes, and `dropped` in its info |
| the Rest of Bus, more than a period behind | the periodic sends it missed: skipped, not sent as a burst ([The Rest of Bus](rest-of-bus.md#the-schedule-of-a-periodic-frame)) | its notes, and `timing` |
| an ECU under test → netsim | when netsim does not read fast enough, the ECU's own queue fills and its `Can_Write` returns `CAN_BUSY` ([Flow control](../../spec/bus-channel.md#7-flow-control)): inside the ECU | nothing: netsim does not see it |

**The Rest of Bus's timing.** The watcher looks at it on each pass:

- At the first periodic send skipped, the note "Rest of Bus: behind real time: periodic sends are skipped".
- Once a second (1 s) has passed without a send skipped: "Rest of Bus: on time again: 37 sends skipped, at most 180 ms late" (the sends skipped since the first note, and the most late a send was meanwhile, in whole ms).
- When the Simulation stops before: "Rest of Bus: stopped while behind real time: …", the same figures.
- Every second while the Rest of Bus runs, a `timing` event: `late_ms`, the most late a periodic send was over the last second (on the host clock, in ms with one decimal), and `skipped`, the periodic sends skipped since the start. The Simulation's info holds the last one (`timing`, `null` before the first and once stopped).

Lateness is only measured on the Rest of Bus, the one sender netsim schedules: how far an ECU under test lags behind is its own time's business (`time_us`).

## Ending

The **watcher** looks at each running ECU under test every 50 ms (and at the Rest of Bus's timing, above):

- **One of its channels closed with a protocol error** (an unknown version in a later hello): it is `failed`, failure `protocol`.
- **One of its channels closed** and netsim started it: if its command has exited, it is `exited` ("exited with status N"). Otherwise the watcher waits up to 0.5 s from when it first saw the channel closed, for the command to exit, before reporting it `closed` ("Bus Channel Body closed"). An ECU that closes its channels while exiting is thus reported `exited`.
- **One of its channels closed** and it was attached to: `closed`.
- **Its command exited**, its channels still open: `exited`.

An ECU under test that ends is released: detached from its routers, its command stopped (if still running), its channels closed. Its `frames_sent_by` becomes `null` and `ended_mid_run` true: **the Rest of Bus does not take it over**, since it was built at start. When other ECUs under test still run, the note says so: "door: exited with status 0: its Frames are no longer sent (the Rest of Bus does not take over an ECU under test that ends)" (the part in parentheses only when the Rest of Bus is played). When it was the last one, the note is only the reason.

The Simulation has **ended** once no ECU under test runs any more (each is stopped, closed, exited or failed). `wait(timeout)` returns true then. The command line and the GUI both stop the Simulation once it has ended.

## Stopping

`stop()` first aborts a `start()` in progress (above), then, once that has returned:

1. The Simulation is `stopping`.
2. The Rest of Bus stops, then the watcher.
3. Each ECU under test `starting` or `running` is released and becomes `stopped`, reason "stopped". Each that was played by the Rest of Bus has its `frames_sent_by` cleared (and an `ecu` event says so).
4. The Simulation is `stopped`, and it has ended.

Stopping a started ECU sends its command `SIGTERM`, then `SIGKILL` if it has not exited after 10 s, then removes the files at its channels' socket paths. `stop()` on a stopped Simulation does nothing. `abort()` takes no lock and emits nothing, so it is safe in a signal handler; `stop()` must follow it.

## Events

A subscriber (`subscribe(capacity)`, then `unsubscribe(id)`) gets each event through a bounded channel of `capacity` events, emitted on the thread that caused it. Emitting never waits: when a subscriber's channel is full, it loses the event, and once there is room again it gets one `lagged` event with the count lost. Each event is written as a JSON object (`Event::to_json`):

| `type` | Fields | When |
|---|---|---|
| `simulation` | `state` | The Simulation changes state. |
| `ecu` | the ECU under test's info (below) | One changes state, or who sends its Frames changes; and at most once a second while Frames dropped to it are counted. |
| `trace` | `entry`: a [Trace entry](trace.md) | Each Frame: `rx` from an ECU under test, `tx` from the Rest of Bus. |
| `console` | `application`, `line` | Each line of a started ECU under test's console. |
| `note` | `application` (or `null`), `text` | What a person running it should know. The text starts with `<application>: ` when it is about one ECU under test. |
| `lagged` | `count` | This subscriber lost `count` events: it fell behind. Only that subscriber gets it. |
| `timing` | `late_ms`, `skipped` | Every second while the Rest of Bus runs ([Keeping up with real time](#keeping-up-with-real-time)). |

An ECU under test's info: `application`, `ecu`, `manifest` (absolute path), `attach`, `buses` (its channels' buses, in order), `state`, `reason`, `failure`, `frames_sent_by`, `ended_mid_run`, `dropped` (an object: bus → count).

A Simulation's info: `state`, `network` (`name`, `contributors`, `buses`), `rest_of_bus`, `ecus` (each one's info), and `timing` (the last `timing` event's `late_ms` and `skipped`, or `null`).

## Time

The Trace's host clock starts when `start()` is called: `host_us` of every entry counts from there. `rx` entries also carry the ECU's own time ([The Trace](trace.md#times)).

## Constants

| Constant | Value | Use |
|---|---|---|
| connect timeout | 30 s (option) | How long to wait for each socket to accept. |
| start wait | 1 s | How long an attached channel may stay silent at start; then how long its hello request may wait. |
| hello wait (started ECU) | 5 s per channel | How long a started ECU's hello may take. |
| writer queue | 1000 Frames | Frames kept for an ECU under test that does not read. |
| watcher period | 50 ms | How often ended ECUs, and the Rest of Bus's timing, are looked at. |
| timing period | 1 s | How often `timing` events, and `ecu` events for changed drop counts, go out. |
| on time again | 1 s | How long the Rest of Bus must skip no send to be on time again. |
| exit grace | 0.5 s | How long a closed channel waits for its command to exit, to report `exited`. |
| stop grace | 10 s | `SIGTERM` to `SIGKILL`. |
