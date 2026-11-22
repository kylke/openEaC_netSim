# SPDX-License-Identifier: Apache-2.0
"""The Rest of Bus plays the other ECUs: periodic Frames on the host clock with
no drift and no bursts, on-change Frames once at start, then when they change."""
import time

from netsim import RestOfBus, decode
from netsim.rest_of_bus import next_due


def test_next_due_has_no_drift():
    assert next_due(1.000, 0.05, now=1.001) == 1.05


def test_next_due_skips_missed_periods_instead_of_a_burst():
    # The host stalled from 1.0 to 1.3: next send one period after now, not at 1.05, 1.10...
    assert abs(next_due(1.000, 0.05, now=1.3) - 1.35) < 1e-9


class FakeChannel:
    def __init__(self):
        self.sent = []

    def send(self, can_id, data, extended=False):
        self.sent.append((time.monotonic(), can_id, bytes(data)))


def test_the_bcm_around_the_door(body):
    channel = FakeChannel()
    rest = RestOfBus(body, "Door", {"Body": channel}).start()
    time.sleep(0.32)
    rest.stop()
    ids = {can_id for _, can_id, _ in channel.sent}
    assert ids == {0x200}  # only the Bcm's Frame: the Door's are the ECU under test's
    times = [t for t, _, _ in channel.sent]
    assert 6 <= len(times) <= 8  # every 50 ms, the first at once
    assert decode(body.frames["BcmCommand"], channel.sent[0][2]) == {"LockRequest": 0, "VehicleSpeed": 0}


def test_on_change_frames_go_out_once_at_start_then_on_change(body):
    """With the Bcm under test, the Rest of Bus is the Door: DoorWindow (on change)
    goes out once with its initial value, then only when WindowPos changes."""
    channel = FakeChannel()
    rest = RestOfBus(body, "Bcm", {"Body": channel}).start()
    time.sleep(0.25)
    rest.set(WindowPos=5)
    rest.set(WindowPos=5)  # no change: nothing sent
    time.sleep(0.05)
    rest.stop()
    window = [data for _, can_id, data in channel.sent if can_id == 0x121]
    assert [decode(body.frames["DoorWindow"], d)["WindowPos"] for d in window] == [0, 5]
    status = [data for _, can_id, data in channel.sent if can_id == 0x120]
    assert 3 <= len(status) <= 4  # every 100 ms
    assert decode(body.frames["DoorStatus"], status[0])["DoorTemp"] == -40


def test_buses_without_a_channel_are_not_played(body):
    rest = RestOfBus(body, "Door", {})
    assert rest.frames == []
