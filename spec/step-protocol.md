<!-- Copied verbatim from openEaC (spec/step-protocol.md), which owns this contract; never edited here.
     rust/netsim-core/tests/spec_copy.rs fails when it differs from openEaC's copy: then copy it again. -->

# Step protocol, version 1

The **step protocol** runs an emulated ECU in **Simulation time** (adr/0013): one **Step** at a time, its clock standing still between two Steps. A program outside the emulator gives the ECU its frames and says until when to run; the ECU runs, sends its frames and says when it is done. This document is the contract between the two:

- the **ECU side**: the CAN driver of the ECU, running in the emulator (here `testbed/targets/mps2-an386/mcal/CanSim/src/CanSim.c`);
- the **clock side**: the program that decides when the ECU may run. It can be a network simulator, or a small program that follows another clock, such as SIL Kit's. It also plays the bus.

"Must", "must not" and "may" are requirements; everything else is explanation. The frames of all the ECU's CAN controllers travel here. How a Target starts an ECU is in its `mcal/README.md`. The test vectors at the end are checked against the mps2-an386 CAN driver by the test `cansim-step`.

## 1. Transport

Two named pipes (FIFOs) of the host carry bytes, one in each direction, each a stream of records (section 3):

| Pipe | Direction |
|---|---|
| `<build>/apps/<app>/<app>.step.in` | clock side → ECU side |
| `<build>/apps/<app>/<app>.step.out` | ECU side → clock side |

- Whoever starts the ECU creates the pipes if they are missing, and leaves them there: a pipe that nobody has open holds no bytes, so one left by an earlier run is as good as new. It must refuse to start a second ECU on the same pipes (an ECU whose clock side was killed still stands there). The clock side may create them too, and may open them before or after the ECU starts.
- The ECU side opens both pipes for reading and writing, so it never sees the clock side leave. The clock side should open `.step.out` for reading only: it then reads the end of the stream when the emulator has ended.
- **One clock side at a time.** The protocol does not detect a second one: the two would take each other's bytes.
- The clock side must write the records of one Step with whole writes of at most 4096 bytes (`PIPE_BUF` on Linux), each made of whole records: the host then never cuts a record, even if the program is killed.
- The clock side must keep reading while the ECU runs: when `.step.out` is full, the ECU stands still until there is room.

## 2. A run

1. **The ECU sends a hello** when its CAN driver initializes (`Can_Init`), and stands still. `Can_Init` is time 0 of the ECU's clock, so the time in this hello is not exactly 0 (about 2 µs on `mps2-an386`). What the ECU does before it takes the same emulated time in every run.
2. **The clock side starts a Step**: it sends the ECU's frames, if any, then a `run` with the time until which the ECU may run.
3. **The ECU gives each frame** to its CAN Interface in the order received, one after the other from the start of the Step, and runs. It sends its own frames as they go out, each with the time at which it was written.
4. **The ECU ends the Step** with a `done`, which holds the time at which it really stopped, and stands still again. Every frame of the Step comes before its `done`.
5. Back to 2.

- **An ECU stands still for as long as it takes**: there is no timeout on either side. A breakpoint, in the ECU or in the clock side, delays the run and changes nothing else.
- **A Step ends at its time or a little after**, never before: the ECU finishes what it does with its interrupts disabled. The next Step still ends at its own time, so lateness does not add up. The Target's `mcal/README.md` says how late a Step usually ends.
- **A `run` whose time is not after the ECU's own** gets a `done` at once.
- The size of a Step is the clock side's choice, and may change from one Step to the next.
- An ECU's time starts at its `Can_Init`. A clock side whose clock is not at 0 then, because the ECU joined later, adds the difference.

### Taking over

If the clock side ends, the ECU finishes its Step and stands still. Another may take over from there:

1. it sends a hello request with a `token` that no earlier clock side of this ECU is likely to have used, such as a random number;
2. it drops all it reads until the hello with that token. What comes before belongs to the earlier clock side: the rest of a record, frames, a `done`, and hellos that answer its requests;
3. the hello's time is where the ECU stands, and the next `run` goes on from there.

An ECU still running a Step answers at the end of that Step. A clock side that does not know whether it is the ECU's first may always start this way. Answering takes the ECU a few instructions: compared with a run without the hello request, its later Steps may end, and its frames be sent, a little earlier or later (less than 1 µs on `mps2-an386`).

### An ECU that starts again

A hello in place of the `done` of a Step means that the ECU initialized its CAN driver again (after a reset, for example): its clock starts again from that hello, it stands still, and no `done` comes for that Step. The frames it has read, or sent, before are not taken back.

## 3. Framing

Each record is encoded with **COBS** (Consistent Overhead Byte Stuffing, Cheshire and Baker, 1999) and followed by one `0x00` byte. COBS removes every `0x00` from the record, so `0x00` appears on the wire only as a delimiter.

- **Sending:** encode the record with COBS, append `0x00`, write both.
- **Receiving:** collect bytes up to the next `0x00` (not included), COBS-decode them; that is one record.
- An empty record (two `0x00` in a row) carries nothing and is ignored. A sender may send a `0x00` alone to make sure the receiver starts at a record boundary.
- A run of bytes that does not COBS-decode is dropped; the receiver continues with the next `0x00`. This is how a receiver resynchronizes after garbage, or when it takes over.
- In version 1, a record is at most 21 bytes, so at most 23 bytes on the wire with its COBS byte and delimiter; it never reaches the 254-byte runs where COBS uses the code `0xFF`. A receiver may drop a longer run.

## 4. Records

All integers are unsigned and little endian. The first byte of a record is its type. A time in ns is a `u64` counted from the ECU's `Can_Init`.

### hello (`0x00`), ECU side → clock side

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x00` |
| 1 | `protocol_version` | u8 | `1` |
| 2 | `controllers` | u32 | bit N is set when the ECU has the CAN controller with `id` N |
| 6 | `time_ns` | u64 | the ECU's time, at which it stands still |
| 14 | `token` | u32 | the hello request's, or 0 when the CAN driver initializes |

Exactly 18 bytes. The ECU side sends one when its CAN driver initializes and one for each hello request, each after a `0x00` alone, so that a clock side that takes over finds where it starts. The clock side must refuse a `protocol_version` it does not know.

### frame (`0x01`), both directions

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x01` |
| 1 | `controller_id` | u8 | the `id` of the CAN controller that sends or receives the frame |
| 2 | `frame` | `11 + length` bytes | the frame, a frame record |

Exactly `13 + length` bytes. The **frame record** inside is:

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x01` |
| 1 | `can_id` | u32 | the CAN identifier without flag bits: 11 bits (`0` to `0x7FF`) or, when `extended`, 29 bits (`0` to `0x1FFFFFFF`) |
| 5 | `flags` | u8 | bit 0 `extended` (29-bit id), bit 1 `remote` (remote frame); bits 2 to 7 are 0 |
| 6 | `length` | u8 | the number of data bytes, `0` to `8` (not a DLC code) |
| 7 | `time_us` | u32 | ECU side → clock side: see below. Clock side → ECU side: `0` |
| 11 | `data` | `length` bytes | the frame's data |

A sender must set the bits of `flags` it does not use to 0. `time_us` of a frame the ECU sends is the ECU's time when its CAN Interface handed it to the driver (`Can_Write`), in µs, rounded down. It wraps after 2^32 µs (about 71.6 minutes); the times of the Step's `done` and of the one before tell how often. In a frame to the ECU it is 0.

### hello request (`0x02`), clock side → ECU side

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x02` |
| 1 | `token` | u32 | any number but 0: the hello that answers has the same |

Exactly 5 bytes.

### run (`0x03`), clock side → ECU side

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x03` |
| 1 | `until_ns` | u64 | the time until which the ECU runs |

Exactly 9 bytes. The clock side must not send another before the ECU's `done`.

### done (`0x04`), ECU side → clock side

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x04` |
| 1 | `time_ns` | u64 | the time at which the ECU stopped |

Exactly 9 bytes.

## 5. Receiving

A receiver (either side) must drop, without other effect:

- a run that does not decode, a record of an unknown type or of the wrong size, and a record that only the receiver's own side sends;
- a frame that is not exactly `13 + length` bytes, whose `length` is above 8, whose frame record is not of type `0x01`, or that is a remote frame;
- a frame for a controller the ECU does not have.

The ECU side also drops the frames for a CAN controller that is not started: those before the first `run` come during `Can_Init`, so none of them is received.

## 6. Flow control

- **Clock side → ECU side:** any number of frames may come before a `run`. The ECU's software takes time to receive each one, and other interrupts of the ECU may run between two of them. A Step with more frames than it can receive in that time ends late. Smaller Steps bring the frames closer to when a real bus would.
- **ECU side → clock side:** `Can_Write` returns `CAN_BUSY` when the driver's queue is full, as a real controller with full mailboxes does. A frame counts as on the bus, and is confirmed (`CanIf_TxConfirmation`), once its record is written to the pipe, during the Step. Stopping the controller drops the frames not yet written to the pipe, unconfirmed.

## 7. Versions

Any change to the records of this document makes a new protocol version, announced by the hello.

## 8. Test vectors

Each row gives the fields of a record, the record and its bytes on the wire (COBS, then the `0x00` delimiter). The driver's `tests/step/vectors.py` reads this table from this document.

| Vector | Fields | Record | On the wire |
|---|---|---|---|
| hello of an ECU with controller 0 | `type=hello version=1 controllers=0x1 time_ns=0 token=0` | `00 01 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00` | `01 03 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 00` |
| hello of an ECU taken over at 1.5 s | `type=hello version=1 controllers=0x1 time_ns=1500009520 token=0xc0de0001` | `00 01 01 00 00 00 30 54 68 59 00 00 00 00 01 00 de c0` | `01 03 01 01 01 01 05 30 54 68 59 01 01 01 02 01 03 de c0 00` |
| hello request | `type=hello_request token=0xc0de0001` | `02 01 00 de c0` | `03 02 01 03 de c0 00` |
| run until 1 ms | `type=run until_ns=1000000` | `03 40 42 0f 00 00 00 00 00` | `05 03 40 42 0f 01 01 01 01 01 00` |
| run until about 815 hours | `type=run until_ns=0xa6b7c8d9e0f12` | `03 12 0f 9e 8d 7c 6b 0a 00` | `09 03 12 0f 9e 8d 7c 6b 0a 01 00` |
| done, 40 ns late | `type=done time_ns=1000040` | `04 68 42 0f 00 00 00 00 00` | `05 04 68 42 0f 01 01 01 01 01 00` |
| DoorStatus from the Door ECU, at 100 ms | `type=frame controller=0 can_id=0x120 extended=0 time_us=100000 data=0201231500000000` | `01 00 01 20 01 00 00 00 08 a0 86 01 00 02 01 23 15 00 00 00 00` | `02 01 04 01 20 01 01 01 05 08 a0 86 01 05 02 01 23 15 01 01 01 01 00` |
| BcmCommand sent to the ECU | `type=frame controller=0 can_id=0x200 extended=0 time_us=0 data=02341200` | `01 00 01 00 02 00 00 00 04 00 00 00 00 02 34 12 00` | `02 01 02 01 02 02 01 01 02 04 01 01 01 04 02 34 12 01 00` |
| extended id, no zero byte in the frame record | `type=frame controller=3 can_id=0x18daf110 extended=1 time_us=0x12345678 data=0102030405060708` | `01 03 01 10 f1 da 18 01 08 78 56 34 12 01 02 03 04 05 06 07 08` | `16 01 03 01 10 f1 da 18 01 08 78 56 34 12 01 02 03 04 05 06 07 08 00` |
| no data | `type=frame controller=0 can_id=0x7ff extended=0 time_us=0 data=` | `01 00 01 ff 07 00 00 00 00 00 00 00 00` | `02 01 04 01 ff 07 01 01 01 01 01 01 01 01 00` |

A receiver must drop each of these (section 5):

| Vector | Why | On the wire |
|---|---|---|
| bad COBS | the code `05` announces 4 more bytes, 2 follow | `05 01 02 00` |
| last group one byte short | a BcmCommand (`data=01341201`) that lost its last byte: the code `05` announces 4 more bytes, 3 follow | `02 01 02 01 02 02 01 01 02 04 01 01 01 05 01 34 12 00` |
| unknown type | type `0x7f` | `03 7f 01 00` |
| hello request without its token | a hello request is exactly 5 bytes | `02 02 00` |
| run of 8 bytes | a run is exactly 9 bytes | `05 03 40 42 0f 01 01 01 01 00` |
| run of 10 bytes | a run is exactly 9 bytes | `05 03 40 42 0f 01 01 01 01 02 01 00` |
| frame record alone | no `controller_id` | `02 01 02 02 01 01 02 04 01 01 01 05 01 02 03 04 00` |
| frame record of another type | the frame record starts with `02` | `02 01 02 02 02 02 01 01 02 01 01 01 01 02 01 00` |
| 9 data bytes | `length` above 8 | `02 01 04 01 20 01 01 01 02 09 01 01 01 0a 01 02 03 04 05 06 07 08 09 00` |
| size and length disagree | `length=4`, 2 data bytes | `02 01 04 01 01 02 01 01 02 04 01 01 01 03 01 02 00` |
| remote frame | `flags` bit 1 | `02 01 04 01 01 02 01 02 02 01 01 01 01 01 00` |
