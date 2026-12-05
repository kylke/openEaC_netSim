// SPDX-License-Identifier: Apache-2.0
import { describe, expect, it } from "vitest";
import { apply, bounded, connected, CONSOLE_LINES, GAP, NOTHING, type Held } from "./events";
import { MAX_ENTRIES, TraceStore } from "./trace";
import type { Entry, State } from "./types";

const entry = (host_us: number) => ({ dir: "tx", host_us }) as Entry;
const state = (seq: number) => ({ seq, simulation: { state: "running", ecus: [] } }) as unknown as State;
const empty: Held = NOTHING;

describe("a batch", () => {
  it("puts Trace entries in the store, and nothing else changes", () => {
    const trace = new TraceStore();
    expect(apply(empty, [{ seq: 1, type: "trace", entry: entry(1) }, { seq: 2, type: "trace", entry: entry(2) }], trace)).toBeNull();
    expect(trace.entries.map((e) => e.host_us)).toEqual([1, 2]);
  });

  it("a reset drops the Trace, consoles and notes held before it", () => {
    const trace = new TraceStore();
    trace.add([entry(0)]);
    const held = { ...empty, consoles: { door: ["old"] }, notes: [{ seq: 1, text: "old" }] };
    const after = apply(held, [{ seq: 5, type: "reset" }, { seq: 6, type: "trace", entry: entry(6) }], trace)!;
    expect(trace.entries.map((e) => e.host_us)).toEqual([6]);
    expect(after.consoles).toEqual({});
    expect(after.notes).toEqual([]);
  });

  it("console lines and notes are kept, bounded", () => {
    const trace = new TraceStore();
    const after = apply(
      empty,
      [
        { seq: 1, type: "console", application: "door", line: "a" },
        { seq: 2, type: "note", application: "door", text: "door: started" },
        { seq: 3, type: "console", application: "door", line: "b" },
      ],
      trace,
    )!;
    expect(after.consoles).toEqual({ door: ["a", "b"] });
    expect(after.notes).toEqual([{ seq: 2, text: "door: started" }]);
    expect(bounded([1, 2, 3], 2)).toEqual([2, 3]);
  });
});

describe("a large batch", () => {
  it("is applied whole: a browser that fell behind gets up to 200,000 events at once", () => {
    const trace = new TraceStore();
    const events = Array.from({ length: 200_000 }, (_, i) => ({ seq: i + 1, type: "trace" as const, entry: entry(i) }));
    const held = { ...empty };
    expect(apply(held, events, trace)).toBeNull();
    expect(trace.entries.length).toBe(MAX_ENTRIES); // the newest, as the store keeps them
    expect(trace.entries[MAX_ENTRIES - 1].host_us).toBe(199_999);
    expect(held.seq).toBe(200_000);
  });
});

describe("a timing event", () => {
  it("goes into the state's simulation, without a state event", () => {
    const held = { ...empty, state: state(1) };
    const after = apply(held, [{ seq: 2, type: "timing", late_ms: 0.4, skipped: 3 }], new TraceStore())!;
    expect(after.state!.simulation!.timing).toEqual({ late_ms: 0.4, skipped: 3 });
  });

  it("does nothing without a Simulation", () => {
    expect(apply(empty, [{ seq: 2, type: "timing", late_ms: 0.4, skipped: 0 }], new TraceStore())).toBeNull();
  });
});

describe("a console gap", () => {
  it("is shown as netsim's, not as the ECU's line, and kept by the bound", () => {
    const events = [
      { seq: 1, type: "console" as const, application: "door", line: "…", gap: true as const },
      ...Array.from({ length: CONSOLE_LINES - 1 }, (_, i) => ({ seq: 1 + i, type: "console" as const, application: "door", line: "…" })),
    ];
    const lines = apply({ ...empty, consoles: { door: ["held"] } }, events, new TraceStore())!.consoles.door;
    expect(lines.length).toBe(CONSOLE_LINES);
    expect(lines[0]).toBe(GAP);
    expect(lines[1]).toBe("…"); // the ECU's own
  });
});

describe("connecting", () => {
  it("keeps the consoles: lines missed come back as events", () => {
    const after = connected({ ...empty, consoles: { door: ["a"] }, seq: 5 }, state(10), new TraceStore());
    expect(after.consoles).toEqual({ door: ["a"] });
  });

  it("drops what it held when the server is a new netsim: its seq is below the last event's", () => {
    const trace = new TraceStore();
    trace.add([entry(1)]);
    let held = connected(empty, state(100), trace);
    held = apply(held, [{ seq: 150, type: "console", application: "door", line: "old" }, { seq: 151, type: "trace", entry: entry(2) }], trace) ?? held;
    expect(held.seq).toBe(151);
    held = connected(held, state(151), trace);
    expect(trace.entries.length).toBe(2);
    held = connected(held, state(120), trace); // above the last state's 100, below 151
    expect(trace.entries.length).toBe(0);
    expect(held.consoles).toEqual({});
  });
});
