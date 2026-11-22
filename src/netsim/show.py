# SPDX-License-Identifier: Apache-2.0
"""A network as text: its Contributors, buses, ECUs, and Frames by bus and id
with their Signals; or as JSON, the whole value (origin, unset, filled)."""
import json

from .trace import number


def conversion_text(c):
    if c is None:
        return ""
    if c["kind"] == "values":
        return "values " + " ".join(f"{raw}={name}" for raw, name in c["values"].items())
    text = "raw"
    if c["factor"] != 1:
        text += f"*{number(c['factor'])}"
    if c["offset"]:
        text += f"{'+' if c['offset'] > 0 else '-'}{number(abs(c['offset']))}"
    if text == "raw":
        return c["unit"]
    return f"{text} {c['unit']}".rstrip()


def receivers_text(s):
    parts = []
    for ecu, r in s["receivers"].items():
        parts.append(f"{ecu} (timeout {r['timeout_ms']} ms)" if r["timeout_ms"] is not None else ecu)
    return "-> " + ", ".join(parts) if parts else ""


def send_text(pdu):
    return pdu["send"] + (f" {pdu['period_ms']} ms" if pdu["period_ms"] is not None else "")


def _table(rows, indent):
    """rows of cells, as lines with aligned columns."""
    widths = [max(len(r[i]) for r in rows) for i in range(len(rows[0]))]
    return [(indent + "  ".join(c.ljust(w) for c, w in zip(r, widths))).rstrip() for r in rows]


def show_text(network):
    lines = [f"network {network.name}  language {network.language}  contributors: {', '.join(network.contributors)}", "buses"]
    lines += _table([[b["name"], f"{b['bitrate']} bit/s"] for b in network.buses.values()], "  ")
    lines.append("ECUs")
    lines += _table(
        [[e["name"], e["origin"], f"claimed by {e['claimed_by']}" if e["claimed_by"] else ""] for e in network.ecu_info.values()], "  "
    )
    lines.append("frames")
    for bus in network.buses:
        for f in sorted((f for f in network.frames.values() if f["bus"] == bus), key=lambda f: f["id"]):
            lines.append(f"  {bus} 0x{f['id']:03x} {f['name']}  {f['length']} bytes  sender {f['sender']}  {send_text(f['pdu'])}")
            if f["pdu"]["name"] != f["name"]:
                lines.append(f"    pdu {f['pdu']['name']}")
            signals = f["pdu"]["signals"]
            if signals:
                lines += _table(
                    [
                        [
                            s["name"],
                            f"bit {s['start_bit']}",
                            f"{s['bits']} bit{'s' if s['bits'] != 1 else ''}",
                            s["byte_order"],
                            "signed" if s["signed"] else "unsigned",
                            f"init {s['init']}",
                            conversion_text(s["conversion"]),
                            receivers_text(s),
                        ]
                        for s in signals
                    ],
                    "    ",
                )
    return "\n".join(lines) + "\n"


def show_json(network):
    return json.dumps({"name": network.name, "network": network.value}, indent=2) + "\n"
