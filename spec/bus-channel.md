<!-- Copied verbatim from openEaC (spec/bus-channel.md), which owns this contract; never edited here.
     rust/netsim-core/tests/spec_copy.rs fails when it differs from openEaC's copy: then copy it again. -->

# Bus Channel protocol, version 2

A **Bus Channel** carries the CAN frames of one CAN controller of an emulated ECU to a program outside the emulator, and back (adr/0008). This document is the contract between the two ends, so that a bus-side tool can be written in any language:

- the **ECU side**: the CAN driver of the ECU, running in the emulator (here `testbed/targets/mps2-an386/mcal/CanSim/src/CanSim.c`);
- the **bus side**: the program that plays the bus and the rest of the network (here the Network Simulator, `netsim`, in its own repository, which the Black-box Tests use).

"Must", "must not" and "may" are requirements; everything else is explanation. What a given Target adds (which UART, which timer) is in its `mcal/README.md`. The test vectors at the end are checked against netsim by its `rust/netsim-core/tests/spec_vectors.rs`, and against the mps2-an386 CAN driver by the test `cansim-channel`.

## 1. Transport

A Bus Channel is a reliable, ordered, full-duplex byte stream between one ECU-side CAN controller and one bus-side client. Each direction is an independent stream of records (section 3).

- **One channel per CAN controller.** An ECU with several controllers has several channels; each channel is one bus.
- **Today the transport is a Unix-domain stream socket** (`AF_UNIX`, `SOCK_STREAM`) served by the emulator: the ECU side is the server, the bus side connects. Every language with sockets can use it. Path: `<build>/apps/<app>/<app>.can<N>.sock`, where `N` is the controller's `id` in the Target Description.
- Another stream transport (TCP, for a bus side on another machine or in another container) would carry the same bytes, unchanged. It is not wired in the build yet.
- The emulator only moves bytes: it knows nothing of records or frames.

## 2. Connection lifecycle

Observed with QEMU 10.2 (`-chardev socket,...,server=on,wait=on`):

1. **The emulator waits for its clients before it starts the ECU.** It creates the socket of channel 0 and waits for a client; only then does it create the socket of channel 1, and so on, in the order of the controllers. The ECU's CPU starts once every channel has a client. A bus side with several channels must connect them in that order, retrying until each socket exists. The emulator replaces a file left at a socket path by an earlier run; until it does, connecting to that file fails, and the bus side retries.
2. **The ECU sends a hello first** on each channel, when its CAN driver initializes (`Can_Init`), before any frame. Because the CPU waits for the clients, a client connected at startup always receives it.
3. **One client per channel.** A second client's connect succeeds, but it receives nothing while the first is connected. A bus side that needs several programs on one bus must fan the frames out itself.
4. **Disconnect.** If the client disconnects, the ECU keeps running: the bytes it sends meanwhile are lost (the frames are still confirmed to the ECU's CAN Interface), and it receives nothing. A new client may connect; it gets **no new hello** by itself, and its first bytes may be the middle of a record. A client connecting to an ECU already running must therefore drop everything up to and including the first `0x00` (section 3).
5. **Asking for a hello.** A client that joined a running ECU learns the protocol version by sending a **hello request** (section 4): the ECU side answers with a hello, after the records already waiting to go out. Frames may come before that hello; their format is the same in every version so far. An ECU side of version 1 drops the request (a record of unknown type, section 5): a bus side that gets no hello within its own timeout takes the ECU as version 1.

## 3. Framing

Each record is encoded with **COBS** (Consistent Overhead Byte Stuffing, Cheshire and Baker, 1999) and followed by one `0x00` byte. COBS removes every `0x00` from the record, so `0x00` appears on the wire only as a delimiter.

- **Sending:** encode the record with COBS, append `0x00`, write both.
- **Receiving:** collect bytes up to the next `0x00` (not included), COBS-decode them; that is one record.
- An empty record (two `0x00` in a row) carries nothing and is ignored. A sender may send a `0x00` alone to make sure the receiver starts at a record boundary.
- A run of bytes that does not COBS-decode is dropped; the receiver continues with the next `0x00`. This is how a receiver resynchronizes after garbage or a reconnect.
- In versions 1 and 2, a record is at most 19 bytes, so at most 21 bytes on the wire with its COBS byte and delimiter; it never reaches the 254-byte runs where COBS uses the code `0xFF`. A receiver may drop a run longer than 21 bytes.

## 4. Records

All integers are unsigned and little endian. The first byte of a record is its type.

### hello (`0x00`), ECU side → bus side

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x00` |
| 1 | `protocol_version` | u8 | `2` |
| 2 | `controller_id` | u8 | the controller's `id` (the `N` of the socket path) |

A hello is exactly 3 bytes. The ECU side sends one when its CAN driver initializes, and one for each hello request. The bus side must refuse a `protocol_version` it does not know: close the channel and report it, without reading on.

### hello request (`0x02`), bus side → ECU side

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x02` |

A hello request is exactly 1 byte. The ECU side answers with a hello (section 2); when every place of its queue is taken (section 7) it drops the request, and the bus side may ask again. It is the only record a bus side may send before it knows the ECU's version.

### frame (`0x01`), both directions

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | type | u8 | `0x01` |
| 1 | `can_id` | u32 | the CAN identifier without flag bits: 11 bits (`0` to `0x7FF`) or, when `extended`, 29 bits (`0` to `0x1FFFFFFF`) |
| 5 | `flags` | u8 | bit 0 `extended` (29-bit id), bit 1 `remote` (remote frame); bits 2 to 7 are 0 |
| 6 | `length` | u8 | the number of data bytes, `0` to `8` (not a DLC code) |
| 7 | `time_us` | u32 | ECU side → bus side: see section 6. Bus side → ECU side: `0` |
| 11 | `data` | `length` bytes | the frame's data |

A frame record is exactly `11 + length` bytes. A sender must set the bits of `flags` it does not use to 0.

## 5. Receiving

A receiver (either side) must drop, without other effect:

- a run that does not COBS-decode;
- a record of an unknown type, and a hello or a hello request of the wrong size;
- a frame whose size is not `11 + length`, whose `length` is above 8, or that is a remote frame.

The ECU side also drops the frames it receives while its CAN controller is not started; it gives the others to its CAN Interface (`CanIf_RxIndication`) in the order received. The bus side never sends a hello; the ECU side ignores one.

The ECU side sends the frames in the order its CAN Interface wrote them (`Can_Write`).

## 6. Timing

- **`time_us`** of a frame the ECU sends is the ECU's time when its CAN Interface handed the frame to the driver (`Can_Write`), in microseconds since the driver initialized (`Can_Init`). It wraps after 2^32 µs (about 71.6 minutes). It comes from a free-running timer of the Target; the Target's `mcal/README.md` says which, and any limit of it.
- Periods and timeouts of the ECU must be checked in `time_us`, not in the time the bytes arrive: when bytes arrive is not part of the protocol, and the emulator and a busy host delay them.
- `time_us` of a frame sent to the ECU is reserved: the bus side sends 0 and the ECU ignores it.
- The ECU confirms a frame to its CAN Interface (`CanIf_TxConfirmation`) once the last byte of its record has gone to the emulator, whether or not a client reads it: a frame on the channel counts as on the bus.

## 7. Flow control

- **Bus side → ECU side:** there is none at the protocol level. The emulator gives the ECU one byte at a time, when the ECU's receiver can take it; the bytes waiting stay in the socket. A bus side may write as fast as it likes (500 frames written in one go to the Door ECU: no error, and the last one took effect). Whether the ECU's software keeps up is the ECU's business (its CAN Interface may overwrite a Signal before reading it).
- **ECU side → bus side:** the bus side must keep reading. The ECU side holds a few records waiting to go out (the Target's `mcal/README.md` says how many); when they are all waiting, `Can_Write` returns `CAN_BUSY`, as a real controller with full mailboxes does. Stopping the controller drops the frames that have not started going out, unconfirmed.

## 8. Versions

- Any change to the records of this document, including a new record type, makes a new protocol version, announced by the hello. A bus side refuses a version it does not know (section 4); the ECU side has no way to refuse, so a bus side sends only the records of the version the ECU announced (and, before it knows it, only a hello request: section 4).
- Receivers still drop records of unknown type (section 5), so a mistake does not break the stream.
- A bus side may know several versions; it then follows the one the ECU announced.
- History. Version 1: hello and frame. Version 2 adds the hello request, so a client that joins a running ECU can learn its version.
- Planned for later versions, not in version 2: acknowledgement, arbitration, bus-off and error frames (the bus side's job); CAN FD (`length` up to 64, a flag bit for bit rate switching); a bus time sent to the ECU.

## 9. Test vectors

Each row gives the fields of a record, the record and its bytes on the wire (COBS, then the `0x00` delimiter). An implementation must produce exactly these bytes from these fields, and these fields from these bytes. netsim's `spec_vectors.rs` and the driver's `tests/vectors.py` read this table from this document.

| Vector | Fields | Record | On the wire |
|---|---|---|---|
| hello of controller 0 | `type=hello version=2 controller=0` | `00 02 00` | `01 02 02 01 00` |
| hello request, sent to the ECU | `type=hello_request` | `02` | `02 02 00` |
| DoorStatus from the Door ECU, at 100 ms | `type=frame can_id=0x120 extended=0 time_us=100000 data=0201231500000000` | `01 20 01 00 00 00 08 a0 86 01 00 02 01 23 15 00 00 00 00` | `04 01 20 01 01 01 05 08 a0 86 01 05 02 01 23 15 01 01 01 01 00` |
| BcmCommand sent to the ECU | `type=frame can_id=0x200 extended=0 time_us=0 data=02341200` | `01 00 02 00 00 00 04 00 00 00 00 02 34 12 00` | `02 01 02 02 01 01 02 04 01 01 01 04 02 34 12 01 00` |
| extended id, no zero byte | `type=frame can_id=0x18daf110 extended=1 time_us=0x12345678 data=0102030405060708` | `01 10 f1 da 18 01 08 78 56 34 12 01 02 03 04 05 06 07 08` | `14 01 10 f1 da 18 01 08 78 56 34 12 01 02 03 04 05 06 07 08 00` |
| no data | `type=frame can_id=0x7ff extended=0 time_us=0 data=` | `01 ff 07 00 00 00 00 00 00 00 00` | `04 01 ff 07 01 01 01 01 01 01 01 01 00` |

A receiver must drop each of these (section 5):

| Vector | Why | On the wire |
|---|---|---|
| bad COBS | the code `05` announces 4 more bytes, 2 follow | `05 01 02 00` |
| last group one byte short | a BcmCommand (`data=01341201`) that lost its last byte: the code `05` announces 4 more bytes, 3 follow | `02 01 02 02 01 01 02 04 01 01 01 05 01 34 12 00` |
| unknown type | type `0x7f` | `03 7f 01 00` |
| truncated frame | 3 bytes, a frame has at least 11 | `04 01 20 01 00` |
| 9 data bytes | `length` above 8 | `02 01 02 01 01 01 02 09 01 01 01 0a 01 02 03 04 05 06 07 08 09 00` |
| size and length disagree | `length=4`, 2 data bytes | `02 01 02 01 01 01 02 04 01 01 01 03 01 02 00` |
| remote frame | `flags` bit 1 | `02 01 02 01 01 02 02 01 01 01 01 01 00` |
| hello request of 2 bytes | a hello request is exactly 1 byte | `02 02 01 00` |
