# SPDX-License-Identifier: Apache-2.0
"""Signal values <-> frame bytes, with the Communication Domain's meaning:
start_bit is the least significant bit (bit b of byte n is n * 8 + b) for both
byte orders; a big-endian ("Motorola") Signal grows towards the first byte.
A Frame carries one PDU, which spans it (network language 1)."""


def signal_bits(s):
    """Frame bit numbers of Signal s, least significant first. A copy of
    signal_bits() of openEaC's network.star, the only model logic held here
    (adr/0001): tests/test_codec.py checks it against the original."""
    if s["byte_order"] == "little":
        return list(range(s["start_bit"], s["start_bit"] + s["bits"]))
    out = []
    p = s["start_bit"]
    for _ in range(s["bits"]):
        out.append(p)
        p = p + 1 if p % 8 != 7 else (p // 8 - 1) * 8
    return out


def encode(frame, values=None):
    """Bytes of frame with values (signal name -> int); other Signals at init."""
    values = values or {}
    data = bytearray(frame["length"])
    for s in frame["pdu"]["signals"]:
        raw = values.get(s["name"], s["init"]) & ((1 << s["bits"]) - 1)
        for i, b in enumerate(signal_bits(s)):
            if (raw >> i) & 1:
                data[b // 8] |= 1 << (b % 8)
    return bytes(data)


def decode(frame, data):
    """Signal name -> value of every Signal of frame in data."""
    values = {}
    for s in frame["pdu"]["signals"]:
        raw = 0
        for i, b in enumerate(signal_bits(s)):
            if b // 8 < len(data) and (data[b // 8] >> (b % 8)) & 1:
                raw |= 1 << i
        if s["signed"] and raw & (1 << (s["bits"] - 1)):
            raw -= 1 << s["bits"]
        values[s["name"]] = raw
    return values


def physical(signal, raw):
    """The physical value of a raw value of signal, through its conversion: a
    number for linear(...), a name for values(...) (the raw value when it has
    none), the raw value without a conversion."""
    c = signal["conversion"]
    if c is None:
        return raw
    if c["kind"] == "linear":
        return raw * c["factor"] + c["offset"]
    return c["values"].get(raw, raw)


def raw(signal, value):
    """The raw value of a physical value of signal (the inverse of physical())."""
    c = signal["conversion"]
    if c is None or isinstance(value, int) and c["kind"] == "values":
        return value
    if c["kind"] == "linear":
        return round((value - c["offset"]) / c["factor"])
    for r, name in c["values"].items():
        if name == value:
            return r
    raise ValueError(f"{signal['name']} has no value named {value!r}")
