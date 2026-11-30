# SPDX-License-Identifier: Apache-2.0
"""Writes the codec's test vectors from the Python netsim's codec, the
reference (PERF_REWRITE_PLAN.md, step 2): random Frames of non-overlapping
Signals, in both byte orders, of 1 to 64 bits, signed or not, with each kind of
Conversion; then what the codec gives for them: each Signal's bits, encoding,
decoding (also of short data), physical values, and raw values back (with the
errors). The Rust codec's tests (rust/netsim-core/tests/codec_vectors.rs) must
give the same. Integers are written as strings, since they can exceed 64 bits.

    uv run python bench/codec_vectors.py     # rust/netsim-core/tests/data/codec_vectors.json
"""
import json
import random
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "src"))
from netsim.codec import decode, encode, physical, raw, signal_bits  # noqa: E402

OUT = ROOT / "rust" / "netsim-core" / "tests" / "data" / "codec_vectors.json"
SEED = 20261130
FRAMES = 250


def number(x):
    return {"int": str(x)} if isinstance(x, int) else {"float": x}


def value(x):
    return {"name": x} if isinstance(x, str) else number(x)


def conversion(rng, bits):
    kind = rng.choice(["none", "none", "int", "float", "float", "values"])
    if kind == "none":
        return None
    if kind == "int":
        return {"kind": "linear", "factor": rng.choice([1, 2, 3, 10, -1]), "offset": rng.randint(-100, 100), "unit": "u"}
    if kind == "float":
        factor = rng.choice([0.01, 0.1, 0.5, 0.001, 2.5, 0.0625, rng.uniform(-3, 3) or 1.0])
        offset = rng.choice([0, -40, 0.5, rng.uniform(-1000, 1000)])
        return {"kind": "linear", "factor": factor, "offset": offset, "unit": "u"}
    high = min(2 ** bits - 1, 20)
    names = ["off", "on", "error", "it's", "na", "low", "high"]
    raws = rng.sample(range(0, high + 1), min(len(names), high + 1))
    return {"kind": "values", "values": {r: names[i] for i, r in enumerate(raws)}}


def make_frame(rng, n):
    length = rng.randint(1, 8)
    used, signals = set(), []
    for attempt in range(40):
        order = rng.choice(["little", "big"])
        bits = rng.choice([1, 2, 3, 4, 7, 8, 9, 12, 16, 24, 31, 32, 33, 48, 63, 64, rng.randint(1, 64)])
        start = rng.randrange(0, length * 8)
        s = {"name": f"S{n}_{len(signals)}", "start_bit": start, "bits": bits, "byte_order": order,
             "signed": bits > 1 and rng.random() < 0.4}
        positions = signal_bits(s)
        if any(p < 0 or p >= length * 8 or p in used for p in positions):
            continue
        used.update(positions)
        low, high = (-(2 ** (bits - 1)), 2 ** (bits - 1) - 1) if s["signed"] else (0, 2 ** bits - 1)
        s["init"] = rng.choice([0, low, high, rng.randint(low, high)])
        s["conversion"] = conversion(rng, bits)
        signals.append(s)
        if len(signals) >= 6 or rng.random() < 0.15:
            break
    return {"name": f"F{n}", "length": length, "pdu": {"signals": signals}}


def wide_frame(rng, n, order, start, bits, signed):
    """A Frame of one wide Signal: random placement rarely fits one."""
    s = {"name": f"S{n}_0", "start_bit": start, "bits": bits, "byte_order": order, "signed": signed}
    assert all(0 <= p < 64 for p in signal_bits(s)), f"{s} does not fit in 8 bytes (network.star refuses it)"
    low, high = (-(2 ** (bits - 1)), 2 ** (bits - 1) - 1) if signed else (0, 2 ** bits - 1)
    s["init"] = rng.choice([low, high])
    s["conversion"] = conversion(rng, bits)
    return {"name": f"F{n}", "length": 8, "pdu": {"signals": [s]}}


def raw_checks(rng, s):
    """Physical values to turn back into raw ones, with what raw() gives."""
    c = s["conversion"]
    low, high = (-(2 ** (s["bits"] - 1)), 2 ** (s["bits"] - 1) - 1) if s["signed"] else (0, 2 ** s["bits"] - 1)
    inputs = [rng.randint(low, high)]
    if c is not None and c["kind"] == "linear":
        r = rng.randint(low, high)
        p = physical(s, r)
        inputs += [p, p + c["factor"] / 2, rng.uniform(-1000, 1000), c["offset"] + 2.5 * c["factor"]]
    if c is not None and c["kind"] == "values":
        inputs += list(c["values"].values())[:2] + ["nowhere"]
    out = []
    for v in inputs:
        try:
            out.append({"value": value(v), "raw": str(raw(s, v))})
        except ValueError as e:
            out.append({"value": value(v), "error": str(e)})
    return out


def main():
    rng = random.Random(SEED)
    cases = []
    wide = [("little", 0, 64, False), ("little", 0, 64, True), ("big", 56, 64, False), ("big", 56, 64, True),
            ("little", 8, 56, True), ("big", 40, 48, False), ("little", 31, 33, True), ("big", 58, 62, True)]
    frames = [make_frame(rng, n) for n in range(FRAMES)] + [wide_frame(rng, FRAMES + i, *w) for i, w in enumerate(wide)]
    for n, f in enumerate(frames):
        if not f["pdu"]["signals"]:
            continue
        samples = []
        for k in range(4):
            size = f["length"] if k else rng.randint(0, f["length"])  # the first sample may be short
            data = bytes(rng.getrandbits(8) for _ in range(size))
            decoded = decode(f, data)
            samples.append({"data": data.hex(),
                            "decoded": [[name, str(v)] for name, v in decoded.items()],
                            "physical": [[s["name"], value(physical(s, decoded[s["name"]]))] for s in f["pdu"]["signals"]]})
        encodes = []
        for k in range(3):
            values = {s["name"]: rng.randint(-(2 ** s["bits"]), 2 ** s["bits"]) for s in f["pdu"]["signals"] if rng.random() < 0.7}
            encodes.append({"values": [[name, str(v)] for name, v in values.items()], "data": encode(f, values).hex()})
        signals = []
        for s in f["pdu"]["signals"]:
            c = s["conversion"]
            conv = None if c is None else (
                {"kind": "linear", "factor": number(c["factor"]), "offset": number(c["offset"]), "unit": c["unit"]}
                if c["kind"] == "linear" else {"kind": "values", "values": [[str(r), name] for r, name in c["values"].items()]})
            signals.append({"name": s["name"], "start_bit": s["start_bit"], "bits": s["bits"], "byte_order": s["byte_order"],
                            "signed": s["signed"], "init": str(s["init"]), "conversion": conv,
                            "signal_bits": signal_bits(s), "raw_checks": raw_checks(rng, s)})
        cases.append({"name": f["name"], "length": f["length"], "signals": signals, "samples": samples, "encodes": encodes})
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({"seed": SEED, "frames": cases}, separators=(",", ":")) + "\n")
    print(f"{OUT.relative_to(ROOT)}: {len(cases)} Frames, {sum(len(c['signals']) for c in cases)} Signals")


if __name__ == "__main__":
    main()
