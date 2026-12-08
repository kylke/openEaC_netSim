// SPDX-License-Identifier: Apache-2.0
// The bounds of what the browser holds, and the events it ignores
// (docs/design/gui-front-end.md, Applying a batch).
import { describe, expect, it } from "vitest";
import { apply, CONSOLE_LINES, NOTES, NOTHING } from "./events";
import { TraceStore } from "./trace";
import type { Event } from "./types";

describe("the notes", () => {
  it("keep the last 500", () => {
    const notes: Event[] = Array.from({ length: NOTES + 20 }, (_, i) => ({ seq: i + 1, type: "note", application: null, text: `note ${i}` }));
    const held = apply({ ...NOTHING }, notes, new TraceStore())!;
    expect(NOTES).toBe(500);
    expect(held.notes.length).toBe(NOTES);
    expect(held.notes[0]).toEqual({ seq: 21, text: "note 20" });
    expect(held.notes[NOTES - 1]).toEqual({ seq: NOTES + 20, text: `note ${NOTES + 19}` });
  });
});

describe("the consoles", () => {
  it("are bounded each on its own", () => {
    const lines: Event[] = Array.from({ length: CONSOLE_LINES + 1 }, (_, i) => ({ seq: i + 1, type: "console", application: "door", line: `${i}` }));
    lines.push({ seq: CONSOLE_LINES + 2, type: "console", application: "bcm", line: "first" });
    const held = apply({ ...NOTHING }, lines, new TraceStore())!;
    expect(held.consoles.door.length).toBe(CONSOLE_LINES);
    expect(held.consoles.door[0]).toBe("1");
    expect(held.consoles.bcm).toEqual(["first"]);
  });
});

describe("simulation and ecu events", () => {
  it("are ignored: the state event after them carries the same", () => {
    const held = { ...NOTHING, seq: 3 };
    const events = [
      { seq: 4, type: "simulation", state: "running" },
      { seq: 5, type: "ecu", application: "door" },
    ] as unknown as Event[];
    expect(apply(held, events, new TraceStore())).toBeNull();
    expect(held.seq).toBe(5); // only the last seq seen moves
    expect(held.state).toBeNull();
  });
});
