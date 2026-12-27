<!-- SPDX-License-Identifier: Apache-2.0 -->

# The GUI

```
netsim gui [door.sim.json] [--manifest door.ecu.json ...] [--network ... [--value ...]] [--port 7420] [--no-browser]
```

serves the GUI on `127.0.0.1` and opens it in the browser. It prints its URL, which carries a token:

```
netsim: GUI at http://127.0.0.1:7420/#token=Xb3…
```

Open that exact URL. On WSL, open it in the Windows browser: it reaches `127.0.0.1` of WSL without any setup. Without the token, the page cannot talk to netsim. Ctrl-C in the terminal stops the GUI and any Simulation it runs.

Only this machine can use the GUI, and only someone who has the token: it lets its user make netsim run the commands of the ECU Manifests they pick. Do not share the URL.

## The page

```
┌ netsim · network DOOR · oem, door-supplier  [running]        door.sim.json  Open… Save Save as… [Stop] ┐
├──────────────────────┬──────────────────────────────────────────────────────────────────────────────────┤
│ ECUs under test      │ Filter: ________  [all directions ▾] ☐ problems only  1,234 Frames  Pause Follow… │
│  door   plays Door   │ time (s)   dir bus  ECU  id    Frame       Signals                               │
│  [running]  on Body  │ 0.110006   rx  Body Door 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 …        │
│  ☐ attach  remove    │ 0.150123   tx  Body      0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h     │
│ Add ECU under test…  │ …                                                                                │
│ Network              ├──────────────────────────────────────────────────────────────────────────────────┤
│  DOOR  Change…       │ [Notes] [door console]                                                           │
│ ☑ play the Rest of Bus│ door: Bus Channel Body: controller 0, protocol version 2                        │
└──────────────────────┴──────────────────────────────────────────────────────────────────────────────────┘
```

### The top bar

- The network played (its value name and Contributors), or "no network".
- The Simulation's state: `stopped`, `starting`, `running` or `stopping`. A red `disconnected` badge shows while the page has lost netsim; it reconnects by itself.
- In [simulation time](#simulation-time): the time reached and the speed, the ECU the Simulation waits for, and the pace.
- The Simulation file it was opened from or saved to, or "unsaved Simulation".
- **Open…**: open a Simulation file (`*.sim.json`). Disabled while a Simulation runs.
- **Save**: save to that file. Without one, it asks where, as **Save as…** does. Both are disabled while there is neither an ECU under test nor an outside connection.
- **Start**: start a Simulation of what the left side shows. It is disabled when that cannot make a Simulation; hovering over it says why. While a Simulation runs, it becomes **Stop**.

An error from netsim (a manifest that does not load, a file that cannot be written) shows in a red bar below, until you dismiss it.

### Left: what the Simulation is made of

Nothing here can change while a Simulation runs.

- **ECUs under test**: one entry per ECU Manifest, in the order they start. Each shows its ECU Application's name, the ECU it plays, its buses, the manifest's path, and its state:

  | State | Meaning |
  |---|---|
  | `stopped` | Not running (no Simulation, or the Simulation stopped it). |
  | `starting` | Being started, or attached to. |
  | `running` | Its Bus Channels are connected (in simulation time, its step pipes). |
  | `closed` | It closed a Bus Channel, or its step pipes. |
  | `exited` | Its command ended. |
  | `failed` | It could not start, or broke the protocol of its Bus Channels or step pipes. |

  When it ended or failed, the reason is shown under it. While the Simulation runs, it also says "its Frames: played by the Rest of Bus" for one that could not start and that the Rest of Bus plays, or "its Frames are no longer sent" for one that ended mid-run. When Frames to it were dropped because it did not read them (paused in a debugger, or a host too slow), it says how many per bus ("Body: 1234 Frames dropped"): the Trace lists them, but it never received them. A manifest that no longer loads shows its problem.
- **attach**: connect to the ECU already running instead of starting it. It is ticked, and cannot be changed, for a manifest without a command (in simulation time, a `step` without one).
- **remove**: take it out of the Simulation.
- **Add ECU under test…**: pick its ECU Manifest (`*.ecu.json`). The same manifest cannot be added twice.
- **Network**: the network played, by default the one the manifests name ("from the ECU Manifests"). **Change…** picks a network file (`*.star`) and, when it defines several, the value to play. **use the manifests'** goes back to the default.
- **Outside connections**: shown when the Simulation file has some: the buses each shares, and the ECUs played outside ([Sharing buses through SIL Kit](sil-kit.md)). They cannot be edited here; saving keeps them. In simulation time, the top bar says **waits for silkit** while [the outside tools](sil-kit.md#in-simulation-time) are not ready; the Notes say more.
- **play the Rest of Bus**: when unticked, netsim only traces the ECUs under test.
- **run in simulation time**: see [below](#simulation-time).
- Below, in red: why this cannot make a Simulation yet (no network, two manifests naming different networks, an ECU not in the network…).

### Simulation time

**run in simulation time** is ticked at first: every run of the same Simulation gives the same Trace, however busy the computer is ([Simulation time](cli.md#simulation-time)). Each ECU Manifest needs a `step`; the red text names one that has none. Untick it to run in host time, through the ECUs' Bus Channels. The choice is not saved in the Simulation file.

The top bar then shows:

- **the time reached and the speed**: `12.3 s, 0.60 × real time` means that one second of the Simulation takes the computer 1.7 s;
- **the pace**: **at most real time** (the default), or **as fast as possible**. You can change it while the Simulation runs; it never changes the Trace;
- **waits for door**, when an ECU has not finished its Step for more than 1 s: at a breakpoint, say. The whole Simulation stands still until it goes on.

At either pace, the Simulation waits for the pages that show it, so that none misses a Frame: a page that shows a very busy bus slows it down. A page that has stopped reading is no longer waited for after 5 s; it catches up when it is back.

### Picking files

Files are picked on the machine netsim runs on, not the browser's. The picker lists a folder's sub-folders and only the files of the kind asked for, without hidden ones (names starting with `.`). Click a folder to open it, type a folder's path and press **Go**, or go to the parent folder with **Up**. It opens at the folder you used last in this browser, or at the folder netsim runs in. Clicking a file picks it.

- When picking a network, type the **network value** first if the file defines several (empty: its only one).
- To save, go to a folder and type a file name (clicking a file copies its name), then **Save**.
- **Cancel**, Escape or a click outside closes the picker.

### Middle: the Trace

A table with one row per Frame, newest at the bottom. It only draws the rows on screen, so it keeps up with a busy bus.

| Column | Content |
|---|---|
| time (s) | In simulation time: that time, for every Frame. Otherwise, for `rx`, the ECU time of the Frame; for `tx` and `ext`, the host time since the Simulation started. In seconds, to the microsecond. Hover over it to see which clock it is. |
| dir | `rx`: sent by an ECU under test. `tx`: sent by the Rest of Bus. `ext`: received from an outside connection. |
| bus | The bus. |
| ECU | The ECU under test that sent an `rx` Frame. |
| id | The CAN id, in hexadecimal. |
| Frame | The Frame's name, or `?` when the network has no Frame with that id on that bus. |
| Signals | Each Signal's physical value with its unit or value name; the raw data for an unknown Frame. A problem follows in brackets. |

- **Filter**: words that must all appear in a row's Frame name, id (`0x120` or `120`), bus, ECU, Signal names or problem, ignoring case.
- **all directions / rx / tx / ext**: show only one direction.
- **problems only**: only rows with a problem.
- The count of Frames shown, and of all held when a filter hides some.
- **Pause** freezes the table on what it shows. **Resume** goes back to the live Trace, which kept filling meanwhile.
- **Follow** scrolls to the newest Frame and stays there. Scrolling up stops following; scrolling back to the bottom follows again.
- **Clear** empties this browser's view. netsim keeps its history, for other browsers.
- **Export** downloads the rows shown (after the filters) as `trace.jsonl`, in the form of `netsim … --format jsonl`.
- Clicking a row shows its details below the table: its direction, bus, sending ECU, clock and time, data, any problem, and a table of its Signals, raw and physical.

The page holds the last 100,000 Frames. A new Simulation starts it anew.

### Bottom: notes and consoles

One tab for netsim's **Notes** (the last 500), and one per ECU Application for its **console** (the last 500 lines). A tab stays at its newest line unless you scroll up.

## When the page opens late or reconnects

netsim keeps a history: the last 100,000 Frames of the Trace, 500 notes, and the last 500 console lines of each ECU Application. A page that opens late, or reconnects after a network hiccup or a reload, gets everything it missed that netsim still holds, then the live events. When console lines it missed are gone, the console shows `[netsim: earlier lines are no longer kept]` where they were. A reload of the page forgets a Clear.

Several browsers can watch one `netsim gui`. They see the same Simulation, and any of them can change it. A new Simulation (Start), or a `netsim gui` started anew, starts every browser's view anew.

## Files

Open, Save and Save as… read and write [Simulation files](../../spec/simulation-file.md), as `netsim run` reads them. `netsim gui door.sim.json` opens one at start.

## Without a built front end

A clone that has not built `gui/` serves a page that says how to build it. The API still works. See [Development](../development.md#the-guis-front-end).
