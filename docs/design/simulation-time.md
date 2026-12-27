<!-- SPDX-License-Identifier: Apache-2.0 -->

# Simulation time

A Simulation runs in **simulation time** unless it is asked to run in **host time** ([The Simulation](simulation.md)): one clock for the ECUs under test, the Rest of Bus and the Trace, which moves on only when every ECU under test has finished its Step ([ADR 0007](../../adr/0007-simulations-run-in-simulation-time.md)). Two runs of the same Simulation then give the same Trace, however busy the computer is, and a run may be faster or slower than real time. This page says what differs from host time; everything it does not name is the same.

Host time is asked for with [`--host-time`](../user/cli.md#simulation-time) on the command line, with `create_in_host_time()` in the library, and by unticking [**run in simulation time**](../user/gui.md#simulation-time) in the GUI.

## What it needs

Making the Simulation fails when:

- an ECU Manifest has no `step` ([spec](../../spec/ecu-manifest.md#simulation-time)): "…/door.ecu.json: door cannot run in simulation time: its ECU Manifest has no `step`. Add one, which says how to run it one Step at a time (spec/ecu-manifest.md, Simulation time), or run in host time";
- the setup has more than one outside connection: the Simulation [follows its clock](#with-an-outside-connection), and can follow only one. Or its kind has no clock to follow (SIL Kit's has one);
- the size of a Step, or the duration, is not a whole number of microseconds;
- the size of a Step is less than 0.1 ms (an ECU ends each Step some 10 µs late, and would spend its time on that) or more than 30 minutes (the times of its Frames wrap).

## Starting

Each ECU under test, in the setup's order, is started with its `step.command`, or attached to when it has none or when asked. It uses the two pipes of its `step` and the [step protocol](../../spec/step-protocol.md); its Bus Channels are not used.

1. netsim starts the command, if it starts it, with the same console and the same folder as in host time.
2. It opens the pipes, looking every 5 ms, until an ECU holds them. It locks `out` (`flock`), and fails when another netsim has: "another netsim drives this ECU".
3. To an ECU it attaches to, it sends a hello request with a random token. One it started sends its hello by itself: asking for one could reach another ECU, left standing at the same pipes, before the new one gives up.
4. It waits for the hello with that token, and drops all that comes before. An unknown version is a failure of kind `protocol`; a bus whose `controller` the ECU does not have is one of kind `start`.
5. It notes "door: step protocol version 1, CAN controllers 0", or "door: joined at 12.345010 s of its clock: step protocol version 1, …".

Steps 2 to 4 may take the connect timeout together. Otherwise, and when the command exits first, the ECU has failed to start: "cannot reach it through its step pipes: no hello within 30 s". As in host time, the Rest of Bus then plays it.

Simulation time starts at 0. It is the clock of every ECU netsim started. An ECU it attached to goes on from where it stands: netsim adds the difference to its times.

## The clock

One thread (`clock`) does everything, at each moment T, from 0:

1. **It hands over the Frames** sent up to T, to the ECUs of their bus and to the Trace:
   - first those the ECUs under test sent at or before T, in the order of their times, and in the setup's order at the same time. Each goes to every other ECU on its bus. An ECU ends its Step a few microseconds late: a Frame it sent after T waits for the next Step;
   - then those of the Rest of Bus: those that `set()` made it send since the last Step, then those that are due, in the network's order.
2. **It lets every ECU run** until T + one Step, or until the duration if that comes first. They run at the same time, on as many processors as there are.
3. **It waits** until each has finished, then T moves on.

So a Frame from one ECU reaches the others at the start of the first Step after it was sent. Nothing is ever dropped to an ECU: each one's `dropped` stays 0.

**The Rest of Bus starts at the end of the first Step that ends at 1 ms or later**: an ECU has not started its CAN controllers before it first runs, and would miss the Frames sent once at start. A Frame is then sent every period, at the first Step that starts at its time or after it. With a Step longer than its period, it is sent once per Step.

The size of a Step is 1 ms unless asked otherwise. A smaller one brings Frames to their Receivers sooner, and costs time.

## Waiting

netsim waits for an ECU for as long as it takes: at a breakpoint, the whole Simulation stands still. After 1 s it notes "door: the Simulation waits for it, at 12.345000 s: it has not finished its Step" and `waits_for()` names it; once it has finished, it notes "door: finished its Step after 75.2 s: the Simulation goes on".

It waits for its subscribers too: when the channel of one is full, the Simulation stands still until there is room, so that no subscriber loses an event (once `stop()` is called, for at most 1 s more, so that a subscriber that reads gets the last Step whole). A subscriber that stops reading must unsubscribe.

## With an outside connection

The outside tools and the Simulation then share a clock, and none runs ahead ([ADR 0007](../../adr/0007-simulations-run-in-simulation-time.md)). The connection's clock leads: it grants the Simulation one step after the other, each as long as a Step of the Simulation. [The SIL Kit connection](sil-kit.md#in-simulation-time) says how SIL Kit does it.

1. **Before each step of the shared clock**, that at T = 0 included, the clock says that the last one is finished and waits for the next. Everybody then has reached T, and all that was sent before T has arrived.
2. **Frames from outside** sent before T are handed over with those of the ECUs under test, in the order of the times they were sent at; at the same time, the ECUs' come first. A Frame sent at T itself may have arrived already, or not: it always waits for the next step. Tools that send at the same time arrive in any order, so their Frames are put in the order of the buses, then of the ids (11-bit first). In the Trace they are `ext`, at the time they were sent.
3. **Frames to the outside** are sent in the step that begins at T, when they are handed to the ECUs.

A Frame thus takes one Step from an ECU under test to a tool or back, as between two ECUs under test. The Simulation may stand still within a step (`run_until`, the duration): everybody waits. A step ends at the latest one Step after it began.

**A tool that does not finish its step** stops everybody. After 1 s, a note says so, "silkit: the Simulation waits for the outside tools, at 12.345000 s: one has not finished its step", and `waits_for()` gives the kind of the connection. While the first step has not come, the connection says itself what the start waits for. "silkit: the Simulation goes on after 75.2 s" follows.

**The run has ended** too when the outside ends it ("silkit: the outside ended the run, at 12.345000 s"), or when its clock cannot go on ("silkit: the run cannot go on, at …": then `clock_broke()` is true). What the ECUs and the outside sent up to then is in the Trace.

A Simulation without any ECU under test plays the Rest of Bus for the outside until it is stopped, or for its duration.

**How repeatable it is.** A Simulation with a duration gives the same Trace at every run, as long as each tool shares the clock from the start and itself does the same in every run. It is not, when:

- a tool does not follow the shared clock, or joins later;
- a tool ends the run: the Simulation then ends up to one Step sooner or later;
- two tools send the same id on the same bus at the same time, which no real bus allows.

## Pace

- **Fastest** (the default, but in the GUI): the next Step starts as soon as the last one is finished.
- **At most real time** (the GUI's default; tools that share the clock then go no faster either): before each Step, the clock waits until as much time has passed on the host. It makes up for a delay of at most 100 ms; after a longer one, it goes on from there.

`set_pace()` changes it at any moment. It never changes the Trace.

## Standing still

For tests, the library can make the clock stand still. With `SimulationTime { held: true, .. }`, a started Simulation stands at 0, and **`run_until(t)`** lets it run to t, where it stands still again:

- the Step that would go beyond t ends at t, and the next one starts there;
- the Frames the ECUs sent up to t have been handed over and told to the subscribers, and the Rest of Bus's of t have not: what `set()`, `silence()` and `resume()` change while it stands counts from t;
- every console line an ECU wrote up to t has been told, so a test can also see that a line did **not** come. This needs a command that is the emulator, or becomes it: one that passes the console on (such as `tools/dev`) may be late.

It returns false when the Simulation ends or is stopped first. In a Simulation that is not held, it makes it stand still from the first end of a Step at or after t. When several threads call it, the Simulation runs to the latest of their times, and all of them return there.

The thread that calls it cannot read its subscription meanwhile: the channel needs room for all the events up to t, or the Simulation waits for ever.

## Ending

- **An ECU whose emulator ends** closes its pipes: it is `exited` with its command's status, or `closed` ("its step pipes closed") when its command has not exited 0.5 s later, or was not started by netsim. What it sent before counts. The others go on without it.
- **An ECU that starts again** (its CAN driver initializes in mid-run, after a reset) misses the rest of the Step, and its clock goes on from the end of it. netsim asks it for another hello first: Frames and a `run` for its earlier life may still be in the pipe, and what it does with them is dropped. A note says so: "door: started again: its clock goes on from 0.003000 s, the end of this Step".
- **The Simulation has ended** once no ECU under test runs any more (with an outside connection, [when that ends](#with-an-outside-connection) too), or at its duration, if it has one: the ECUs are then still `running`, until it is stopped. The Frames of ECUs up to the duration are in the Trace; the Rest of Bus sends none at that very moment.
- **Stopping** does not wait for an ECU to finish its Step. An emulator that stands still does not see `SIGTERM`, so netsim also sends it hello requests until it ends.
- **An ECU attached to** keeps standing where it is, and another netsim can take over from there. One that netsim started and left behind because it was killed is different: netsim read its console, so the ECU waits for ever at its next console output, and must be ended by hand (`SIGKILL`).

## Threads

The clock's thread takes the place of the bus channel readers, the writers, the Rest of Bus's thread and the watcher. The console readers stay: a console line comes when the emulator writes it, in no fixed order with the Trace.
