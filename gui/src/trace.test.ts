// SPDX-License-Identifier: Apache-2.0
import { describe, expect, it } from "vitest";
import { clockText, filtered, idText, jsonLines, matches, NO_FILTER, numberText, signalsText, timeText, TraceStore } from "./trace";
import type { Entry } from "./types";

function entry(fields: Partial<Entry> = {}): Entry {
  return {
    dir: "rx",
    bus: "Body",
    ecu: "Door",
    id: 0x120,
    extended: false,
    name: "DoorStatus",
    time_us: 100000,
    host_us: 15000,
    data: "0201231500000000",
    signals: { DoorOpen: 0, DoorLocked: 1, DoorTemp: 21 },
    physical: { DoorOpen: "closed", DoorLocked: 1, DoorTemp: 21 },
    problem: null,
    ...fields,
  };
}

describe("TraceStore", () => {
  it("keeps at most max entries, trimming in steps", () => {
    const store = new TraceStore(100);
    for (let i = 0; i < 25; i++) store.add(Array.from({ length: 10 }, (_, j) => entry({ host_us: i * 10 + j })));
    expect(store.entries.length).toBeLessThanOrEqual(110);
    expect(store.entries.at(-1)!.host_us).toBe(249);
    expect(store.entries[0].host_us).toBe(250 - store.entries.length);
  });

  it("clear starts a new generation", () => {
    const store = new TraceStore();
    store.add([entry()]);
    store.clear();
    expect(store.generation).toBe(1);
  });

  it("tells its listeners, and bumps its version", () => {
    const store = new TraceStore();
    let calls = 0;
    const unsubscribe = store.subscribe(() => calls++);
    store.add([entry()]);
    store.add([]);
    store.clear();
    unsubscribe();
    store.add([entry()]);
    expect(calls).toBe(2);
    expect(store.getVersion()).toBe(3);
  });
});

describe("filters", () => {
  it("match a Frame by name, id, Signal, ECU or problem, every word", () => {
    const e = entry();
    for (const text of ["doorstatus", "0x120", "120", "doortemp", "door", "body DoorStatus"]) {
      expect(matches(e, { ...NO_FILTER, text })).toBe(true);
    }
    expect(matches(e, { ...NO_FILTER, text: "BcmCommand" })).toBe(false);
    expect(matches(e, { ...NO_FILTER, text: "doorstatus 0x200" })).toBe(false);
    expect(matches(entry({ problem: "length 1, expected 8" }), { ...NO_FILTER, text: "length" })).toBe(true);
  });

  it("by direction and problems", () => {
    const rx = entry();
    const tx = entry({ dir: "tx", ecu: null, name: "BcmCommand", id: 0x200 });
    const bad = entry({ problem: "unknown", name: null });
    const ext = entry({ dir: "ext", ecu: null, time_us: null });
    const all = [rx, tx, ext, bad];
    expect(filtered(all, NO_FILTER)).toBe(all); // no copy without a filter
    expect(filtered(all, { ...NO_FILTER, dir: "tx" })).toEqual([tx]);
    expect(filtered(all, { ...NO_FILTER, dir: "ext" })).toEqual([ext]);
    expect(filtered(all, { ...NO_FILTER, problemsOnly: true })).toEqual([bad]);
  });
});

describe("cells", () => {
  it("ids as the CLI writes them", () => {
    expect(idText(entry())).toBe("0x120");
    expect(idText(entry({ id: 0x1abcdef, extended: true }))).toBe("0x01abcdef");
  });

  it("times: ECU time for rx, host time for tx and ext", () => {
    expect(timeText(entry())).toEqual({ clock: "ecu", text: "0.100000" });
    expect(timeText(entry({ dir: "tx", time_us: null, host_us: 50000 }))).toEqual({ clock: "host", text: "0.050000" });
    expect(timeText(entry({ dir: "ext", time_us: null, host_us: 60000 }))).toEqual({ clock: "host", text: "0.060000" });
    expect(timeText(entry({ time_us: null, host_us: 7000 }))).toEqual({ clock: "host", text: "0.007000" }); // never called ECU time
  });

  it("simulation time for every Frame of a Simulation that runs in it", () => {
    expect(timeText(entry({ sim_us: 9700, host_us: undefined }))).toEqual({ clock: "simulation", text: "0.009700" });
    expect(timeText(entry({ dir: "tx", time_us: null, sim_us: 0, host_us: undefined }))).toEqual({ clock: "simulation", text: "0.000000" });
  });

  it("where the clock is, and its speed", () => {
    expect(clockText({ time_us: 12_345_000, speed: 0.6, waits_for: null })).toBe("12.3 s, 0.60 × real time");
    expect(clockText({ time_us: 0, speed: 123.4, waits_for: null })).toBe("0.0 s, 123 × real time");
    expect(clockText({ time_us: 5_000_000, speed: null, waits_for: null })).toBe("5.0 s");
  });

  it("physical values without float noise, with their units", () => {
    expect(numberText(0.01 * 5000)).toBe("50");
    expect(numberText(0.1 + 0.2)).toBe("0.3");
    expect(numberText("closed")).toBe("closed");
    expect(signalsText(entry(), { DoorTemp: "degC" })).toBe("DoorOpen=closed  DoorLocked=1  DoorTemp=21 degC");
    expect(signalsText(entry({ name: null, data: "ab" }), {})).toBe("ab");
  });
});

describe("physical numbers", () => {
  it("are written as the command line writes them (Python's %.10g)", () => {
    // what the command line prints for each (Python 3: "%.10g" % value)
    const cli: [number, string][] = [
      [0.00005, "5e-05"],
      [1.5e-7, "1.5e-07"],
      [1234567890123.5, "1.23456789e+12"],
      [98765432109.25, "9.876543211e+10"],
      [1234567890.5, "1234567890"], // a tie: to the even digit
      [-0.000123456789012, "-0.000123456789"],
      [0.0001, "0.0001"],
      [12.5, "12.5"],
      [-2.5e-300, "-2.5e-300"],
      [9999999999.5, "1e+10"],
    ];
    for (const [value, text] of cli) expect(numberText(value), String(value)).toBe(text);
  });
});

describe("export", () => {
  it("writes JSON lines, as --format jsonl", () => {
    const text = jsonLines([entry(), entry({ id: 0x121 })]);
    expect(text.split("\n").filter(Boolean).map((l) => JSON.parse(l).id)).toEqual([0x120, 0x121]);
  });
});
