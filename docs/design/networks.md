<!-- SPDX-License-Identifier: Apache-2.0 -->

# Networks and Signals

A network (buses, ECUs, Frames, PDUs, Signals) is openEaC's model, written in Starlark with openEaC's `domains/communication/network.star`. netsim reads it, never writes or copies it ([ADR 0001](../../adr/0001-python-reading-network-files-by-path.md)).

## Reading a network file

A network file is given by its path. It is normally the OEM's Network Description (such as `body.star`, which defines `BODY`), or a Network Extension of it (`door.star`, which defines `DOOR = extend(BODY, …)`), when the OEM's file lacks something the Simulation needs.

- The file is evaluated with **starlark-rust** (the `starlark` crate), at the version of openEaC's `generator/Cargo.lock`: the engine of openEaC's Config Generator, so the same file gives the same value and the same errors. Dialect: `extended`; globals: `standard`.
- Each `load("path", …)` is resolved **relative to the loading file's folder** (as the Config Generator does), and the loaded module is evaluated the same way, recursively, then frozen. So the file finds `network.star` by itself: netsim never looks for it. A file that loads itself, directly or through others, is an error at the `load()` that closes the cycle ("load cycle through <file>").
- An error in a file is a Starlark error carrying the file and line of the faulty call; netsim shows it whole ("the network does not load").

### Choosing the value

A file may define several values. The network is one value whose name is given (`--value`, `network.value`); without a name:

1. Collect the names assigned at the top level of the file, in order: every line matching `^NAME =` where `NAME` starts with a letter (so not `_private` names). The Starlark module gives no list of its names, so the source is read.
2. Keep those whose value is a network: a dict with `language` and `contributors` keys. A name loaded from another file is not assigned in this one, so `door.star` gives only `DOOR`, not the `BODY` it loads.
3. Exactly one must remain. With none: "defines no network value; name one with --value". With several: "defines several network values: A, B; name one with --value".

A named value that the file does not define, or that is not a network, is an error.

### Checking it

netsim knows **Network Language 1** and refuses any other ("network language 2 is not supported (known: [1])"). `network.star` has checked the whole value, and every field holds its default when unset, so netsim applies no default and checks no rule of the model. It only refuses a value it cannot use (a field that is missing or of the wrong type, a Signal that does not fit in 8 bytes), which `network.star` never makes.

## The value

In language 1, the value is (from `network.star`):

```
{"language", "contributors": [name, …],
 "buses":  [{"name", "bitrate"}],
 "ecus":   [{"name", "origin", "claimed_by"}],
 "frames": [{"name", "bus", "id", "sender", "length",
             "pdu": {"name", "send", "period_ms",
                     "signals": [{"name", "start_bit", "bits", "byte_order", "signed", "init",
                                  "conversion", "receivers": {ecu: {"timeout_ms"}}}]}}]}
```

and every object also has `origin` (the Contributor that created it), `unset` (optional fields still at their default) and `filled` (field → the Contributor that set it later).

- `id`: an 11-bit CAN id. `length`: 1 to 8 bytes. A Frame carries exactly one PDU.
- `send`: `periodic` (every `period_ms`), `on_change` (when a Signal changes; no `period_ms`), or `mixed` (both).
- `conversion`: `None`, `{"kind": "linear", "factor", "offset", "unit"}`, or `{"kind": "values", "values": {raw: name}}`.
- Frame, PDU and Signal names are unique in the network; a (bus, id) pair is used by one Frame.

netsim's view of it is the `Network` object ([library API](library-api.md#networks)): its name (the value's), its buses, ECUs and Frames in order, and lookups: a bus, an ECU, a Frame or a Signal by name, the Frame of a Signal, a Frame by bus and id, the Frames an ECU sends.

## Signals in a Frame

### Bit positions

Frame bits are numbered `byte * 8 + bit`, bit 0 being the least significant bit of byte 0. A Signal's `start_bit` is the position of its **least significant bit**, for both byte orders, as AUTOSAR numbers it. Its bits, least significant first:

- `little` (Intel): `start_bit`, `start_bit + 1`, …, `start_bit + bits - 1`.
- `big` (Motorola): from `p = start_bit`, `bits` times: take `p`; then if `p % 8 != 7`, `p + 1`, else `(p // 8 - 1) * 8` (the first bit of the previous byte). The Signal grows towards the first byte.

Example: `DoorAngle` (start 16, 12 bits, big) has bits `16 … 23, 8, 9, 10, 11`.

This rule is `network.star`'s `signal_bits()`. netsim holds a copy, the only model logic it holds. Tests compare it with the original, on openEaC's networks and on Signals of several lengths at every start bit of 8 bytes, in both byte orders.

### Encoding

The data of a Frame is `length` zero bytes, then for each Signal of its PDU: its value (the given one, or its `init`), masked to its `bits` (so a negative value is written in two's complement), bit `i` of it set at the Signal's `i`-th position.

### Decoding

For each Signal, read its bits from the data (a bit beyond the data reads as 0), least significant first. A `signed` Signal whose top bit is set is negative: subtract `2^bits`. The result maps every Signal name of the Frame to its raw value, in the PDU's order.

### Physical values

- No Conversion: the raw value.
- `linear`: `raw * factor + offset` (in `unit`).
- `values`: the name of the raw value, or the raw value when it has none.

And back, from a physical value to a raw one: no Conversion, or an integer given for a `values` Signal, is taken as raw; `linear` gives `round((value - offset) / factor)`, half to even; a name of `values` gives its raw value, and an unknown name is an error.

Shown as text, a float is formatted with 10 significant digits (`%.10g`), so `0.1 * 3` shows as `0.3`, not `0.30000000000000004`.

## `netsim show`

The text form, line by line:

```
network <value>  language <n>  contributors: <a>, <b>
buses
  <bus>  <bitrate> bit/s                                  one per bus, aligned
ECUs
  <ecu>  <origin>  [claimed by <contributor>]             one per ECU, aligned
frames
  <bus> 0x<id, 3 hex digits> <frame>  <length> bytes  sender <ecu>  <send>[ <period_ms> ms]
    [pdu <name>]                                          only when it differs from the Frame's
    <signal>  bit <start>  <n> bit[s]  <byte order>  signed|unsigned  init <init>  <conversion>  [-> <receivers>]
```

- Frames are listed bus by bus (in the network's order of buses), by id within a bus.
- The Signal lines of one Frame are aligned in columns; trailing spaces are removed.
- `<conversion>`: empty without one; `values 0=closed 1=open` for named values; for linear: just the unit when the factor is 1 and the offset 0, otherwise `raw*<factor>[+|-<offset>] <unit>` (the factor omitted when 1, the offset when 0), such as `raw*0.01 km/h`.
- `<receivers>`: `-> Bcm, Door (timeout 200 ms)`: each receiving ECU, with its timeout when set.

The JSON form is `{"name": <value name>, "network": <the value>}`, indented by 2, with a final newline.
