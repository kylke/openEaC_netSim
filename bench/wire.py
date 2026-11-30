# SPDX-License-Identifier: Apache-2.0
"""The ECU side of Bus Channels, for the parity check and the load scenarios:
records, COBS, and a fake ECU side. Written here rather than imported from
netsim, so that they do not depend on the implementation they judge."""
import os
import socket
import threading


def cobs(data):
    out, block = bytearray(), bytearray()
    for byte in data:
        if byte == 0:
            out += bytes([len(block) + 1]) + block
            block.clear()
        else:
            block.append(byte)
            if len(block) == 254:
                out += b"\xff" + block
                block.clear()
    return bytes(out + bytes([len(block) + 1]) + block + b"\0")


def uncobs(run):
    out, i = bytearray(), 0
    while i < len(run):
        code = run[i]
        out += run[i + 1:i + code]
        i += code
        if code < 0xFF and i < len(run):
            out.append(0)
    return bytes(out)


def hello(version=2, controller=0):
    return cobs(bytes([0x00, version, controller]))


def frame(can_id, data, time_us=0, extended=False):
    head = bytes([0x01]) + can_id.to_bytes(4, "little") + bytes([1 if extended else 0, len(data)]) + time_us.to_bytes(4, "little")
    return cobs(head + data)


class EcuSide:
    """The ECU side of one Bus Channel: a Unix socket server for one client.
    read=False: it never reads what netsim sends (an ECU that stopped reading)."""

    def __init__(self, path, read=True):
        self.path, self.received, self.read = path, bytearray(), read
        if os.path.exists(path):  # left by an earlier side at the same path
            os.unlink(path)
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        self.server.listen(1)
        self.connected = threading.Event()
        threading.Thread(target=self._serve, daemon=True).start()

    def _serve(self):
        try:
            self.client, _ = self.server.accept()
        except OSError:
            return
        self.connected.set()
        while self.read:
            try:
                chunk = self.client.recv(65536)
            except OSError:
                return
            if not chunk:
                return
            self.received += chunk

    def send(self, data):
        if not self.connected.wait(10):
            raise RuntimeError(f"netsim did not connect to {self.path}")
        self.client.sendall(data)

    def records(self):
        """The records netsim sent, decoded."""
        return [uncobs(run) for run in bytes(self.received).split(b"\0") if run]

    def hello_requested(self):
        return any(r[:1] == b"\x02" for r in self.records())

    def frames(self):
        """The frames netsim sent, as (id as hex text, data as hex text)."""
        return [(f"0x{int.from_bytes(r[1:5], 'little'):x}", r[11:11 + r[6]].hex()) for r in self.records() if r[:1] == b"\x01"]

    def first_frames(self):
        """The first data netsim sent for each id, and whether it sent hello requests."""
        first, requests = {}, 0
        for run in bytes(self.received).split(b"\0"):
            if not run:
                continue
            record = uncobs(run)
            if record[:1] == b"\x02":
                requests += 1
            elif record[:1] == b"\x01":
                can_id = int.from_bytes(record[1:5], "little")
                first.setdefault(f"0x{can_id:x}", record[11:11 + record[6]].hex())
        return {"first_data_by_id": dict(sorted(first.items())), "hello_requests": requests > 0}

    def close(self):
        for s in (getattr(self, "client", None), self.server):
            if s is not None:
                try:
                    s.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                s.close()
