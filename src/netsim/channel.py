# SPDX-License-Identifier: Apache-2.0
"""Bus Channels: the record stream between an emulated CAN controller and the
Bus Side, protocol versions 1 and 2 (spec/bus-channel.md). COBS-framed records,
each followed by 0x00; a hello first, then frames. A client that joins a running
ECU asks for a hello (version 2)."""
import queue
import socket
import struct
import threading
import time
from dataclasses import dataclass

PROTOCOL_VERSION = 2  # the latest this tool knows
KNOWN_VERSIONS = (1, 2)
RECORD_HELLO = 0x00
RECORD_FRAME = 0x01
RECORD_HELLO_REQUEST = 0x02
FLAG_EXTENDED = 0x01
FLAG_REMOTE = 0x02
_FRAME_HEADER = struct.Struct("<BIBBI")  # type, can_id, flags, length, time_us
MAX_LENGTH = 8  # classic CAN
MAX_WIRE_RUN = 20  # longest record of versions 1 and 2 (19 bytes) plus its COBS byte


class ProtocolError(Exception):
    """The ECU side does not follow the Bus Channel protocol this tool knows."""


def cobs_encode(data):
    out = bytearray([0])
    code_pos, code = 0, 1
    for byte in data:
        if byte == 0:
            out[code_pos] = code
            code_pos, code = len(out), 1
            out.append(0)
        else:
            out.append(byte)
            code += 1
            if code == 0xFF:
                out[code_pos] = code
                code_pos, code = len(out), 1
                out.append(0)
    out[code_pos] = code
    return bytes(out) + b"\0"


def cobs_decode(data):
    out = bytearray()
    i = 0
    while i < len(data):
        code = data[i]
        if code == 0 or i + code > len(data):  # the last group ends at the end
            raise ValueError("malformed COBS record")
        out += data[i + 1 : i + code]
        i += code
        if code != 0xFF and i < len(data):
            out.append(0)
    return bytes(out)


@dataclass
class Frame:
    can_id: int
    data: bytes
    time_us: int = 0  # ECU time of a frame the ECU sent
    extended: bool = False
    host_time: float = 0.0  # time.monotonic() when the host read or wrote it


def frame_record(can_id, data, extended=False, time_us=0):
    """The frame record (before COBS) of a frame."""
    flags = FLAG_EXTENDED if extended else 0
    return _FRAME_HEADER.pack(RECORD_FRAME, can_id, flags, len(data), time_us) + bytes(data)


def hello_request_record():
    """The hello request record (before COBS), bus side -> ECU side."""
    return bytes([RECORD_HELLO_REQUEST])


def parse_record(record, host_time=0.0):
    """A decoded record: ("hello", protocol_version, controller_id), a Frame, or
    None for a record a receiver drops (spec/bus-channel.md, Receiving)."""
    if len(record) == 3 and record[0] == RECORD_HELLO:
        return ("hello", record[1], record[2])
    if len(record) >= _FRAME_HEADER.size and record[0] == RECORD_FRAME:
        _, can_id, flags, length, time_us = _FRAME_HEADER.unpack_from(record)
        if length <= MAX_LENGTH and len(record) == _FRAME_HEADER.size + length and not flags & FLAG_REMOTE:
            data = bytes(record[_FRAME_HEADER.size :])
            return Frame(can_id, data, time_us, bool(flags & FLAG_EXTENDED), host_time)
    return None


class BusChannel:
    """One Bus Channel, connected to the Unix socket the emulator serves.

    The first run of bytes the ECU side sends decides how the channel started:
    a hello (the ECU started with this client), or anything else (the client
    joined an ECU already running, spec section 2): that first run may be the
    end of a record and is dropped, and the channel asks for a hello. When
    nothing comes at first, the channel asks for a hello too (start())."""

    def __init__(self, path, connect_timeout=5.0, on_received=None, on_sent=None, alive=None, queue_received=True):
        """on_received, on_sent: listeners given here see every frame, from the
        first one (listen() may come after frames were read). alive: called
        while connecting; when it returns false (the ECU side's process died),
        connecting stops with a ConnectionError. queue_received: keep received
        frames for receive(); a client that only listens passes False, so that
        nothing piles up."""
        deadline = time.monotonic() + connect_timeout
        while True:
            self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                self.sock.connect(path)
                break
            except OSError:
                self.sock.close()
                if alive is not None and not alive():
                    raise ConnectionError(f"{path}: the ECU side ended before serving its socket")
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.02)
        self._queue_received = queue_received
        self.path = path
        self.hello = None  # (protocol_version, controller_id)
        self.joined_running = False  # its first record was not a hello: the ECU was already running
        self.error = None  # a ProtocolError that stopped the reader
        self.closed = threading.Event()
        self._started = threading.Event()  # first run of bytes seen
        self._records = queue.Queue()
        self._send_lock = threading.Lock()
        self._ask_lock = threading.Lock()  # self.hello and self._asked change under it
        self._asked = False  # a hello request was sent when the channel started
        self._hellos = threading.Condition()
        self._hello_count = 0  # hellos received so far
        self._listeners = [on_received] if on_received else []
        self._sent_listeners = [on_sent] if on_sent else []
        self._thread = threading.Thread(target=self._read, daemon=True)
        self._thread.start()

    def _read(self):
        buffer = b""
        try:
            while self.error is None:
                try:
                    chunk = self.sock.recv(4096)
                except OSError:
                    break
                if not chunk:
                    break
                buffer += chunk
                while b"\0" in buffer and self.error is None:
                    raw, buffer = buffer.split(b"\0", 1)
                    self._run(raw, time.monotonic())
        finally:
            self._started.set()
            self.closed.set()
            self._records.put(None)

    def _run(self, raw, host_time):
        first = not self._started.is_set()
        try:
            record = parse_record(cobs_decode(raw), host_time) if raw and len(raw) <= MAX_WIRE_RUN else None
        except ValueError:
            record = None
        if isinstance(record, tuple):
            self._hello(record)
        elif first and raw:
            self.joined_running = True  # up to and including the first 0x00: dropped
            self._ask_hello_once()
        elif isinstance(record, Frame):
            for listener in list(self._listeners):
                listener(record)
            if self._queue_received:
                self._records.put(record)
        if raw:
            self._started.set()

    def _ask_hello_once(self):
        """Asks for a hello (spec section 2) unless one came or was asked for
        already: the reader and start() may both decide it at the same moment.
        An ECU of version 1 drops the request; its frames are read all the same.
        True when this call sent the request."""
        with self._ask_lock:
            if self.hello is not None or self._asked:
                return False
            self._asked = True
        self._send_hello_request()
        return True

    def _send_hello_request(self):
        try:
            with self._send_lock:
                self.sock.sendall(cobs_encode(hello_request_record()))
        except OSError:
            pass  # closed: the reader reports it

    def _hello(self, record):
        _, version, controller = record
        with self._ask_lock:
            self.hello = (version, controller)
        if version not in KNOWN_VERSIONS:
            # Refuse it: close and report, without reading on (spec section 4).
            known = ", ".join(str(v) for v in KNOWN_VERSIONS)
            self.error = ProtocolError(f"{self.path}: Bus Channel protocol version {version}, this tool knows {known}")
            try:
                self.sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        with self._hellos:
            self._hello_count += 1
            self._hellos.notify_all()

    def wait_hello(self, timeout=1.0):
        """Waits until a hello has been received; True if one has."""
        with self._hellos:
            return self._hellos.wait_for(lambda: self._hello_count > 0 or self.closed.is_set(), timeout) and self.hello is not None

    def request_hello(self, timeout=1.0):
        """Sends a hello request and waits for the hello that answers it; returns
        the controller id. Raises ProtocolError when none comes (an ECU of
        version 1, or one whose queue was full) or the version is unknown, and
        ConnectionError when the channel closes first."""
        with self._hellos:
            seen = self._hello_count
        self._send_hello_request()
        with self._hellos:
            self._hellos.wait_for(lambda: self._hello_count > seen or self.closed.is_set(), timeout)
            answered = self._hello_count > seen
        if self.error is not None:
            raise self.error
        if answered:
            return self.hello[1]
        if self.closed.is_set():
            raise ConnectionError(f"{self.path}: the Bus Channel closed before a hello answered the hello request")
        raise ProtocolError(f"{self.path}: no hello within {timeout} s of a hello request")

    def start(self, timeout=1.0):
        """Waits for how the channel starts. Returns:
        "hello"    the ECU sent its hello first;
        "running"  it sent something else first: it was already running
                   (joined_running);
        "silent"   nothing came within timeout: a running ECU with nothing to
                   send, or one slower to start than timeout;
        "closed"   the ECU side closed the channel before sending anything.
        When "running" or "silent", the channel has asked for a hello: wait_hello()
        tells whether one came; without one the ECU is taken as version 1.
        Raises ProtocolError on a protocol version this tool does not know."""
        self._started.wait(timeout)
        if self.error is not None:
            raise self.error
        if self.joined_running:
            return "running"
        if self.hello is not None:
            return "hello"
        if self.closed.is_set():
            return "closed"  # otherwise the first run would be a hello or a join
        if not self._ask_hello_once() and self.hello is not None:
            return "hello"  # it came just now, before the request went
        return "silent"

    def expect_hello(self, timeout=5.0):
        """Waits for the ECU's hello and returns the controller id. Raises
        ProtocolError when anything else comes first or the version is unknown."""
        if not self._started.wait(timeout) or self.hello is None and self.error is None:
            raise ProtocolError(f"{self.path}: expected a hello record first")
        if self.error is not None:
            raise self.error
        return self.hello[1]

    def receive(self, timeout=1.0):
        """Next frame the ECU sent, or None when none comes within timeout."""
        try:
            frame = self._records.get(timeout=timeout)
        except queue.Empty:
            return None
        if frame is None:
            self._records.put(None)  # closed: every later call returns at once
        return frame

    def listen(self, callback):
        """Calls callback(frame) from the reader thread for every frame the ECU sends."""
        self._listeners.append(callback)

    def listen_sent(self, callback):
        """Calls callback(frame) for every frame sent to the ECU, once written."""
        self._sent_listeners.append(callback)

    def send(self, can_id, data, extended=False):
        with self._send_lock:
            self.sock.sendall(cobs_encode(frame_record(can_id, data, extended)))
            frame = Frame(can_id, bytes(data), 0, extended, time.monotonic())
        for listener in list(self._sent_listeners):
            listener(frame)
        return frame

    def close(self):
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.sock.close()
