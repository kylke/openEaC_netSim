# SPDX-License-Identifier: Apache-2.0
"""netsim follows the Bus Channel protocol: the test vectors of
spec/bus-channel.md (the copy of openEaC's), read from the document itself so
they cannot drift apart; and how a channel starts (spec section 2)."""
import os
import re
import threading
import time

import pytest

from conftest import frame_bytes, hello
from netsim.channel import BusChannel, Frame, ProtocolError, cobs_decode, cobs_encode, frame_record, hello_request_record, parse_record

SPEC = os.path.join(os.path.dirname(__file__), "..", "spec", "bus-channel.md")


def _rows(columns):
    """Rows of the tables with this many columns whose cells after the first are in backticks."""
    with open(SPEC) as f:
        text = f.read()
    pattern = r"^\| ([^|`]+) \|" + r" `([^`]*)` \|" * (columns - 1) + "$"
    rows = re.findall(pattern, text, re.MULTILINE)
    assert rows, f"no {columns}-column test vector in {SPEC}"
    return rows


def _bytes(cell):
    return bytes.fromhex(cell)


VALID = _rows(4)
DROPPED = [(name, wire) for name, wire in re.findall(r"^\| ([^|`]+) \| [^|]+ \| `([0-9a-f ]+)` \|$", open(SPEC).read(), re.MULTILINE)]


def _fields(cell):
    fields = dict(item.split("=", 1) for item in cell.split())
    if fields["type"] == "hello":
        return ("hello", int(fields["version"]), int(fields["controller"]))
    if fields["type"] == "hello_request":
        return "hello_request"
    return Frame(int(fields["can_id"], 0), bytes.fromhex(fields["data"]), int(fields["time_us"], 0), fields["extended"] == "1")


def test_the_spec_has_vectors():
    assert len(VALID) >= 5
    assert len(DROPPED) >= 6


@pytest.mark.parametrize("name,fields,record,wire", VALID, ids=[row[0] for row in VALID])
def test_valid_vector(name, fields, record, wire):
    expected = _fields(fields)
    record, wire = _bytes(record), _bytes(wire)
    assert cobs_encode(record) == wire
    assert cobs_decode(wire[:-1]) == record
    if expected == "hello_request":  # bus side -> ECU side: netsim only sends it
        assert hello_request_record() == record
        return
    assert parse_record(record) == expected
    if isinstance(expected, Frame):
        assert frame_record(expected.can_id, expected.data, expected.extended, expected.time_us) == record


@pytest.mark.parametrize("name,wire", DROPPED, ids=[row[0] for row in DROPPED])
def test_dropped_vector(name, wire):
    wire = _bytes(wire)
    assert wire.endswith(b"\0") and b"\0" not in wire[:-1]
    try:
        record = cobs_decode(wire[:-1])
    except ValueError:
        return
    assert parse_record(record) is None


def test_a_group_longer_than_the_record_is_malformed():
    """A record that lost its last byte must not decode one byte short."""
    with pytest.raises(ValueError):
        cobs_decode(bytes.fromhex("05 01 34 12"))


def test_a_channel_starts_with_the_ecus_hello(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(hello(controller=2) + frame_bytes(0x120, b"\x01", time_us=7))
    assert channel.start() == "hello"
    assert channel.hello == (2, 2) and not channel.joined_running
    frame = channel.receive()
    assert (frame.can_id, frame.data, frame.time_us) == (0x120, b"\x01", 7)
    channel.close()


def test_joining_a_running_ecu_drops_up_to_the_first_zero(ecu_side):
    """The first run may be the tail of a record: here the tail of a frame record
    for 0x120 that decodes as a valid frame for 0x7ff. It must be dropped."""
    side = ecu_side()
    channel = BusChannel(side.path)
    tail = frame_bytes(0x7FF, b"")
    side.send(tail + frame_bytes(0x121, b"\x02\x00", time_us=1000))
    assert channel.start() == "running"
    assert channel.hello is None and channel.joined_running
    frame = channel.receive()
    assert (frame.can_id, frame.data, frame.time_us) == (0x121, b"\x02\x00", 1000)
    assert channel.receive(timeout=0.1) is None
    assert side.hello_requests() == 1  # spec section 2: it asked for a hello
    channel.close()


def test_a_joined_channel_takes_the_hello_that_answers_its_request(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(frame_bytes(0x7FF, b""))  # the tail of a record: joined a running ECU
    assert channel.start() == "running"
    side.send(frame_bytes(0x120, b"\x05") + hello(controller=3))
    assert channel.wait_hello(timeout=1)
    assert channel.hello == (2, 3)
    assert channel.receive().data == b"\x05"
    channel.close()


def test_request_hello_returns_the_controller_of_the_answer(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(hello(controller=1))
    assert channel.start() == "hello"
    threading.Thread(target=lambda: (time.sleep(0.05), side.send(hello(controller=1)))).start()
    assert channel.request_hello(timeout=2) == 1
    assert side.hello_requests() == 1
    channel.close()


def test_request_hello_fails_without_an_answer(ecu_side):
    """An ECU of version 1 drops the request."""
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(hello(version=1))
    assert channel.start() == "hello"
    with pytest.raises(ProtocolError, match="no hello"):
        channel.request_hello(timeout=0.1)
    channel.close()


def test_request_hello_on_a_channel_that_closes(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(hello())
    assert channel.start() == "hello"
    threading.Thread(target=lambda: (time.sleep(0.05), side.close())).start()
    with pytest.raises(ConnectionError, match="closed before a hello answered"):
        channel.request_hello(timeout=2)
    channel.close()


class SlowToDecide(BusChannel):
    """A channel whose "asked already" flag takes 5 ms to read: it widens the
    moment between looking at the flag and setting it, so that two callers
    without a lock always both decide to ask."""

    @property
    def _asked(self):
        value = self.__dict__.get("_asked_value", False)
        time.sleep(0.005)  # read, then slow: the others read it meanwhile
        return value

    @_asked.setter
    def _asked(self, value):
        self.__dict__["_asked_value"] = value


def test_one_hello_request_when_the_reader_and_start_decide_it_at_once(ecu_side):
    """The reader (a first run that is not a hello) and start() (its timeout) may
    both decide to ask for a hello at the same moment."""
    side = ecu_side()
    channel = SlowToDecide(side.path)
    assert side.connected.wait(5)
    barrier = threading.Barrier(4)
    sent = []

    def ask():
        barrier.wait()
        sent.append(channel._ask_hello_once())

    threads = [threading.Thread(target=ask) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert sent.count(True) == 1
    channel.close()
    side._thread.join(1)
    assert side.hello_requests() == 1


def test_a_channel_closed_before_anything_came(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    assert side.connected.wait(5)
    side.close()
    assert channel.start(timeout=2) == "closed"
    assert not channel.joined_running and channel.hello is None
    channel.close()


def test_a_lone_zero_is_not_the_first_run(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(b"\0" + hello())
    assert channel.start() == "hello"
    channel.close()


def test_a_silent_running_ecu_is_taken_as_version_1(ecu_side):
    """Nothing within the timeout: the first run that comes later is still
    dropped (it may be the tail of a record), the next ones are frames."""
    side = ecu_side()
    channel = BusChannel(side.path)
    assert channel.start(timeout=0.1) == "silent"
    side.send(frame_bytes(0x120, b"\x05") + frame_bytes(0x120, b"\x06"))
    assert channel.receive().data == b"\x06"
    channel.close()


def test_a_late_hello_is_still_a_hello(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    assert channel.start(timeout=0.05) == "silent"
    side.send(hello(controller=1) + frame_bytes(0x120, b"\x05"))
    assert channel.receive().data == b"\x05"
    assert channel.hello == (2, 1)
    assert not channel.joined_running  # maybe only slow to start: not known to run
    channel.close()


def test_an_unknown_protocol_version_is_refused(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(hello(version=3) + frame_bytes(0x120, b"\x01"))
    with pytest.raises(ProtocolError, match="version 3"):
        channel.start()
    assert channel.closed.wait(1)
    assert channel.receive(timeout=0.1) is None  # nothing read on
    channel.close()


def test_expect_hello_refuses_a_frame_first(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    side.send(b"\0" + frame_bytes(0x120, b"\x01"))
    with pytest.raises(ProtocolError, match="hello"):
        channel.expect_hello(timeout=1)
    channel.close()


def test_frames_sent_to_the_ecu(ecu_side):
    side = ecu_side()
    channel = BusChannel(side.path)
    sent = []
    channel.listen_sent(sent.append)
    channel.send(0x200, bytes.fromhex("02341200"))
    channel.close()
    side._thread.join(1)
    assert side.frames() == [(0x200, bytes.fromhex("02341200"))]
    assert [(f.can_id, f.time_us) for f in sent] == [(0x200, 0)]
