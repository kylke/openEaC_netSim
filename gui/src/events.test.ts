// SPDX-License-Identifier: Apache-2.0
import { describe, expect, it } from "vitest";
import { apply, bounded, connected, mergeConsole, NOTHING, type Held } from "./events";
import { TraceStore } from "./trace";
import type { Entry, State } from "./types";

const entry = (host_us: number) => ({ dir: "tx", host_us }) as Entry;
const state = (seq: number, consoles: Record<string, string[]> = {}) =>
  ({
    seq,
    simulation: { state: "running", ecus: Object.entries(consoles).map(([application, console]) => ({ application, console })) },
  }) as unknown as State;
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

describe("connecting", () => {
  it("completes the consoles with what the server kept", () => {
    const after = connected({ ...empty, consoles: { door: ["a", "b"] } }, state(10, { door: ["b", "c", "d"] }), new TraceStore());
    expect(after.consoles).toEqual({ door: ["a", "b", "c", "d"] });
    expect(connected(empty, state(10, { door: ["x"] }), new TraceStore()).consoles).toEqual({ door: ["x"] });
  });

  it("drops what it held when the server is a new netsim: its seq is below the last event's", () => {
    const trace = new TraceStore();
    trace.add([entry(1)]);
    let held = connected(empty, state(100, { door: ["old"] }), trace);
    held = apply(held, [{ seq: 150, type: "trace", entry: entry(2) }], trace) ?? held;
    expect(held.seq).toBe(150);
    held = connected(held, state(150), trace);
    expect(trace.entries.length).toBe(2);
    held = connected(held, state(120, { door: ["new"] }), trace); // above the last state's 100, below 150
    expect(trace.entries.length).toBe(0);
    expect(held.consoles).toEqual({ door: ["new"] });
  });
});

describe("console merge", () => {
  it("appends after the overlap, marks a gap", () => {
    expect(mergeConsole(["a", "b", "c"], ["b", "c"])).toEqual(["a", "b", "c"]);
    expect(mergeConsole(["a", "b"], ["b", "c"])).toEqual(["a", "b", "c"]);
    expect(mergeConsole(["a"], ["x", "y"])).toEqual(["a", "…", "x", "y"]);
    expect(mergeConsole([], ["x"])).toEqual(["x"]);
  });
});
