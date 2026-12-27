# SPDX-License-Identifier: Apache-2.0
"""An ECU's side of the step protocol (spec/step-protocol.md), for the load
scenarios. Written here rather than taken from netsim, so that they do not
depend on the implementation they judge."""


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


def hello(token, time_ns=0, version=1, controllers=1):
    return b"\0" + cobs(bytes([0x00, version]) + controllers.to_bytes(4, "little") + time_ns.to_bytes(8, "little") + token)


def frame(can_id, data, time_us, controller=0):
    head = bytes([0x01, controller, 0x01]) + can_id.to_bytes(4, "little") + bytes([0, len(data)])
    return cobs(head + (time_us & 0xFFFFFFFF).to_bytes(4, "little") + data)


def done(time_ns):
    return cobs(b"\x04" + time_ns.to_bytes(8, "little"))


def serve(pipe_in, pipe_out, frames):
    """Plays an ECU that already runs, at 0 of its clock, until the process is
    ended. frames(k): what it sends in its k-th Step of 1 ms, as wire bytes."""
    with open(pipe_in, "r+b", buffering=0) as source, open(pipe_out, "r+b", buffering=0) as sink:
        now, step, pending = 0, 0, b""
        while True:
            *runs, pending = (pending + source.read(65536)).split(b"\0")
            for run in runs:
                # all but the Frames it gets: a run's record is at most 10 bytes, a Frame's at least 14
                if not run or len(run) > 12:
                    continue
                record = uncobs(run)
                if record[0] == 0x02:
                    sink.write(hello(record[1:5], now))
                elif record[0] == 0x03:
                    now = int.from_bytes(record[1:9], "little")
                    answer = memoryview(frames(step) + done(now))
                    while answer:
                        answer = answer[sink.write(answer):]
                    step += 1
