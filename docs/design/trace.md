<!-- SPDX-License-Identifier: Apache-2.0 -->

# The Trace

The Trace is every Frame seen on the buses of a Simulation, in order: those the ECUs under test send (`rx`), those the Rest of Bus sends (`tx`) and those from outside connections (`ext`), each decoded into its Signals. Each Frame becomes one **entry**. The command line prints entries as text or JSON lines, and the GUI shows them in a table.

A Frame an ECU under test sends to another ECU under test is one `rx` entry: it is traced once, as it leaves its sender.

**The order.** All entries come in the order of their simulation times, the same in every run; [The clock](simulation-time.md#the-clock) says which comes first at the same time.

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
| `sim_us` | integer | The simulation time at which the Frame was sent, in µs. |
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

- **Simulation time** (`sim_us`) is the one time of every entry, and the one to judge an ECU under test's periods and timeouts in: for `rx`, when the ECU sent the Frame; for `tx`, the start of the Step it was sent for; for `ext`, when the tool sent it.
- **ECU time** (`time_us`) is a detail of an `rx` Frame: the ECU's own clock, which is not at 0 when netsim attaches to an ECU that already ran, and starts again when the ECU does.

## Text

One line per entry:

```
<clock>  <dir> <bus> <id>[ <name>  <signals>| <data>][  [<problem>]]
```

- `<clock>`: `sim ` then `sim_us` right-aligned on 10 characters, then ` us`.
- `<id>`: `0x` and 3 hexadecimal digits, or 8 for an extended id.
- For a known Frame: a space, its name, two spaces, then each Signal as `Name=<physical>`, followed by ` <unit>` for a linear Conversion with a unit, separated by single spaces. Physical numbers use 10 significant digits.
- For an unknown Frame: two spaces and its data in hexadecimal, or `-` without data.
- A problem follows after two spaces, in brackets. Trailing spaces are removed.

```
sim      51000 us  tx Body 0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h
sim      60000 us  ext Body 0x200 BcmCommand  LockRequest=2 VehicleSpeed=0 km/h
sim     110067 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
sim    1000001 us  rx Body 0x555  ab  [unknown]
sim    1000002 us  rx Body 0x120 DoorStatus  DoorOpen=open DoorLocked=0 DoorAngle=0 DoorTemp=0 degC  [length 1, expected 8]
```

## JSON lines

`--format jsonl` (and the GUI's exports) write each entry as one JSON object on one line, with the fields above, in that order.
