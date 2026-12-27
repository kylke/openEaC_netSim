<!-- SPDX-License-Identifier: Apache-2.0 -->

# The Trace

The Trace is every Frame seen on the buses of a Simulation, in order: those the ECUs under test send (`rx`), those the Rest of Bus sends (`tx`) and those from outside connections (`ext`), each decoded into its Signals. Each Frame becomes one **entry**. The command line prints entries as text or JSON lines, and the GUI shows them in a table.

A Frame an ECU under test sends to another ECU under test is one `rx` entry: it is traced once, as it leaves its sender.

**The order.** The entries of one Bus Channel come in the order its ECU sent them, the Rest of Bus's in the order it sent them, and those of an outside connection's bus in the order it received them. Between two sources (such as two Bus Channels, or a Bus Channel and the Rest of Bus), entries come in the order netsim handled them, which follows host time but is not reproducible from one run to the next. To compare two runs, compare each source's entries on their own. In [simulation time](simulation-time.md), all entries come in the order of their simulation times, the same in every run.

**What it does not show.** An entry is a Frame sent on the bus, not a Frame each ECU under test received: Frames dropped to an ECU under test that did not read are in the Trace (notes and counts say so: [Lost Frames](simulation.md#lost-frames)), and periodic sends the Rest of Bus skipped are not.

## An entry

| Field | Type | Meaning |
|---|---|---|
| `dir` | `"rx"`, `"tx"` or `"ext"` | `rx`: sent by an ECU under test. `tx`: sent by the Rest of Bus. `ext`: received from an outside connection. |
| `bus` | string | The bus. |
| `ecu` | string or `null` | For `rx`, the ECU under test that sent it; `null` for `tx`, and for `ext`: who sent it outside is not known. |
| `id` | integer | The CAN id, without flags. |
| `extended` | boolean | A 29-bit id. |
| `name` | string or `null` | The network's Frame with that id on that bus; `null` when there is none, or the id is extended (language 1 has none). |
| `time_us` | integer or `null` | For `rx`, the ECU time the Frame carries (µs since its CAN driver started, wrapping at 2^32). `null` for `tx` and `ext`. |
| `host_us` | integer | The host's monotonic time when the Frame was read (`rx`, `ext`) or written (`tx`), in µs since the Simulation started, rounded. |
| `sim_us` | integer | In a Simulation that runs in simulation time only, **in place of `host_us`**: the simulation time at which the Frame was sent, in µs. |
| `data` | string | The data, as lowercase hexadecimal (empty for no data). |
| `signals` | object | Each Signal of the Frame → its raw value, in the PDU's order. Empty for an unknown Frame. |
| `physical` | object | Each Signal → its physical value: a number, or a value's name ([Physical values](networks.md#physical-values)). |
| `problem` | string or `null` | What is wrong with it, or `null`. |

## Problems

- `unknown`: no Frame of the network has that id on that bus. Nothing is decoded.
- `length 4, expected 8`: its data's length differs from the Frame's. It is still decoded (missing bits read as 0).
- `sent by Bcm in the network`: an `rx` Frame whose network sender is not the ECU under test that sent it, or an `ext` Frame whose network sender is not an ECU played outside.

The last two may come together, joined by `; `.

## Times

- **ECU time** (`time_us`) is the one to judge an ECU under test's periods and timeouts in. When its bytes arrive depends on the emulator and the host.
- **Host time** (`host_us`) is all a `tx` or `ext` Frame has: frames sent to an ECU carry `time_us` 0 in the protocol, and an outside connection gives no ECU time. It counts from the Simulation's start.

- **Simulation time** (`sim_us`) is the one time of every entry of a Simulation that runs in it: for `rx`, when the ECU sent the Frame; for `tx`, the start of the Step it was sent for. Such an entry has no `host_us`, so that two runs give the same lines.

## Text

One line per entry:

```
<clock>  <dir> <bus> <id>[ <name>  <signals>| <data>][  [<problem>]]
```

- `<clock>`: for `rx`, `ecu ` then `time_us` right-aligned on 10 characters, then ` us`; for `tx` and `ext`, `host ` then `host_us` right-aligned on 9, then ` us`. In simulation time, `sim ` then `sim_us` right-aligned on 10, for every entry. All are 17 characters wide.
- `<id>`: `0x` and 3 hexadecimal digits, or 8 for an extended id.
- For a known Frame: a space, its name, two spaces, then each Signal as `Name=<physical>`, followed by ` <unit>` for a linear Conversion with a unit, separated by single spaces. Physical numbers use 10 significant digits.
- For an unknown Frame: two spaces and its data in hexadecimal, or `-` without data.
- A problem follows after two spaces, in brackets. Trailing spaces are removed.

```
ecu     100000 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
host     50000 us  tx Body 0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h
host     60000 us  ext Body 0x200 BcmCommand  LockRequest=2 VehicleSpeed=0 km/h
sim     100068 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
ecu    1000001 us  rx Body 0x555  ab  [unknown]
ecu    1000002 us  rx Body 0x120 DoorStatus  DoorOpen=open DoorLocked=0 DoorAngle=0 DoorTemp=0 degC  [length 1, expected 8]
```

## JSON lines

`--format jsonl` (and the GUI's exports) write each entry as one JSON object on one line, with the fields above, in that order.
