// SPDX-License-Identifier: Apache-2.0
// What a batch of events does to what the browser holds: the Trace (into its
// store), the consoles and notes (bounded lists), the Workspace's state.
import type { Event, State } from "./types";
import type { TraceStore } from "./trace";

export const CONSOLE_LINES = 500; // as netsim keeps them (gui/workspace.py)
export const GAP = "[netsim: earlier lines are no longer kept]"; // never an ECU's own line
export const NOTES = 500;

export interface Held {
  state: State | null;
  consoles: Record<string, string[]>; // application -> lines
  notes: { seq: number; text: string }[];
  seq: number; // the last event's: a netsim whose seq is below it is a new one
}

export const NOTHING: Held = { state: null, consoles: {}, notes: [], seq: 0 };

export function bounded<T>(list: T[], max: number): T[] {
  return list.length > max ? list.slice(list.length - max) : list;
}

/** Applies a batch; returns what changed besides the Trace (null: nothing). */
export function apply(held: Held, events: Event[], trace: TraceStore): Held | null {
  let { state, consoles, notes } = held;
  let changed = false;
  let seq = held.seq; // not Math.max(...): a batch can hold more events than a call takes arguments
  for (const event of events) if (event.seq > seq) seq = event.seq;
  const entries = [];
  for (const event of events) {
    switch (event.type) {
      case "trace":
        entries.push(event.entry);
        break;
      case "reset":
        entries.length = 0;
        trace.clear();
        consoles = {};
        notes = [];
        changed = true;
        break;
      case "console":
        consoles = { ...consoles, [event.application]: bounded([...(consoles[event.application] ?? []), event.gap ? GAP : event.line], CONSOLE_LINES) };
        changed = true;
        break;
      case "note":
        notes = bounded([...notes, { seq: event.seq, text: event.text }], NOTES);
        changed = true;
        break;
      case "state":
        state = event.state;
        changed = true;
        break;
      case "timing": // every second: no state follows it
        if (state?.simulation) {
          state = { ...state, simulation: { ...state.simulation, timing: { late_ms: event.late_ms, skipped: event.skipped } } };
          changed = true;
        }
        break;
    }
  }
  trace.add(entries);
  if (changed) return { state, consoles, notes, seq };
  held.seq = seq; // only the seq changed: no new render
  return null;
}

/** The state a (re)connecting browser receives first. A server whose seq is
 * below the last one seen is a new netsim: what the browser held is gone (the
 * server also sends a reset). Consoles, like the Trace and notes, come back
 * as the events the browser missed. */
export function connected(held: Held, state: State, trace: TraceStore): Held {
  if (state.seq < held.seq) {
    trace.clear();
    held = { ...NOTHING };
  }
  return { ...held, state, seq: Math.max(held.seq, state.seq) };
}
