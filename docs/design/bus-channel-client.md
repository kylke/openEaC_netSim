<!-- SPDX-License-Identifier: Apache-2.0 -->

# The Bus Channel client

netsim is the bus side of the [Bus Channel protocol](../../spec/bus-channel.md), which openEaC owns. This page says how netsim's client behaves where the spec leaves choices to the bus side. Read the spec first: it defines the records, COBS framing and the connection lifecycle.

netsim knows **protocol versions 1 and 2**.

## Connecting

The ECU side (the emulator) serves a Unix socket per channel. netsim connects to it, retrying every 20 ms:

- until the socket accepts, or `connect_timeout` has passed (default 30 s from the command line and the GUI): then it fails with the last connection error;
- or, for an ECU under test that netsim started, until its command has exited ("the ECU side ended before serving its socket"); for one it attaches to, until the Simulation is stopped.

A file left at the path by an earlier run refuses connections until the emulator replaces it, so retrying covers it too. Each channel's socket is connected in the order of the manifest's channels, which is the order the emulator serves them in.

## How a channel starts

The first **run** of bytes received (the bytes before the first `0x00`, if not empty) tells how the channel started:

- **it is a hello**: the ECU started with this client connected.
- **it is anything else**: the client joined an ECU already running. That run may be the end of a record cut by the connection, so it is **dropped**, even when it happens to decode as a valid frame. The channel is marked as joined, and sends a **hello request** (version 2) at once.

A lone `0x00` (an empty run) decides nothing: senders may use it to make sure the receiver starts at a record boundary.

Waiting for the start (`start(timeout)`, 1 s in a Simulation) gives one of four outcomes:

| Outcome | When | Then |
|---|---|---|
| `hello` | The first run was a hello. | Its version and controller id are known. |
| `running` | The first run was something else. | A hello request was sent. |
| `silent` | Nothing came within the timeout: a running ECU with nothing to send, or one slower to start than the timeout. | A hello request is sent now. The run that comes later is still taken as a first run: dropped unless it is a hello. |
| `closed` | The ECU side closed the channel before sending anything. | Reported as any channel that closes. |

The hello request is sent **at most once** per channel when it starts, whether the reader or `start()` decides it first, and never once a hello has come. After `running` or `silent`, the Simulation waits up to 1 s more for the hello that answers it:

- a hello comes: its version is known (and checked);
- none comes and the channel is still open: the ECU is taken as **version 1**, whose ECU side drops the request (a record of unknown type). Frames are read all the same.

A hello that comes at any time sets the channel's version and controller id.

## An unknown version

A hello with a version netsim does not know is refused, as the spec requires: the channel records the error ("Bus Channel protocol version 3, this tool knows 1, 2"), shuts its socket down and **reads nothing more**. The ECU under test fails with a protocol failure (exit status 3 from the command line).

## Starting an ECU netsim launched

An ECU netsim started from its command must send its hello first on each channel: once every channel is connected, netsim waits up to 5 s for each channel's first run, which must be a hello. Anything else first, or nothing, is a protocol failure ("expected a hello record first").

## Receiving

The reader thread reads the socket, splits it at each `0x00`, and handles each run as a record:

- A run longer than 20 bytes (the longest record of versions 1 and 2, 19 bytes, plus its COBS code) is dropped without decoding.
- A run that does not COBS-decode is dropped. The decoder refuses a code of 0, and a code that announces more bytes than the run holds.
- A decoded record is a hello when it is exactly 3 bytes starting with `0x00`; a frame when it starts with `0x01`, is at least 11 bytes, its `length` is at most 8, its size is exactly `11 + length`, and its `remote` flag is clear. Anything else is dropped.
- Each frame becomes a `Frame`: `can_id`, `data`, `time_us`, `extended`, and `host_time` (the host's monotonic clock when the run was read). It is given to the channel's listeners, in order, on the reader thread. A channel can also keep frames in a queue for `receive()`; a Simulation turns that off, so that nothing piles up.

When the socket closes or fails, the channel is marked closed. `receive()` still returns the Frames queued before, in order, then `None` at once from then on.

## Sending

A frame to the ECU is the frame record with `time_us` 0 and the `extended` flag as given, COBS-encoded with its `0x00`, written whole under a lock (several threads may send on one channel). A write error (the ECU side went away) is raised to the caller. Listeners of sent frames, if any, get a `Frame` with the host time of the write.

netsim sends only frames and hello requests, never a hello.

## Closing

Closing shuts the socket down in both directions, then closes it. The reader then ends.

## Other requests

- `request_hello(timeout)`: sends a hello request and waits for the hello that answers it, returning the controller id. It fails with a protocol error when none comes within the timeout (an ECU of version 1, or one whose queue was full), or with a connection error when the channel closes first. openEaC's Black-box Tests use it.
- `wait_hello(timeout)`: waits until a hello has been received; true if one has.
