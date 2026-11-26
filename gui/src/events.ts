// SPDX-License-Identifier: Apache-2.0
// What a batch of events does to what the browser holds: the Trace (into its
// store), the consoles and notes (bounded lists), the Workspace's state.
import type { Event, State } from "./types";
import type { TraceStore } from "./trace";

export const CONSOLE_LINES = 500;
export const NOTES = 500;

export interface Held {
  state: State | null;
  consoles: Record<string, string[]>; // application -> lines
  notes: { seq: number; text: string }[];
}

export function bounded<T>(list: T[], max: number): T[] {
  return list.length > max ? list.slice(list.length - max) : list;
}

/** Applies a batch; returns what changed besides the Trace (null: nothing). */
export function apply(held: Held, events: Event[], trace: TraceStore): Held | null {
  let { state, consoles, notes } = held;
  let changed = false;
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
        consoles = { ...consoles, [event.application]: bounded([...(consoles[event.application] ?? []), event.line], CONSOLE_LINES) };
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
    }
  }
  trace.add(entries);
  return changed ? { state, consoles, notes } : null;
}

/** The state a (re)connecting browser receives first. A server whose seq went
 * back is a new netsim: what the browser held is gone. */
export function connected(held: Held, state: State, trace: TraceStore): Held {
  if (held.state !== null && state.seq < held.state.seq) {
    trace.clear();
    held = { ...held, notes: [] };
  }
  const consoles = { ...held.consoles };
  for (const ecu of state.simulation?.ecus ?? []) {
    if ((consoles[ecu.application] ?? []).length === 0 && ecu.console) consoles[ecu.application] = ecu.console;
  }
  return { ...held, state, consoles };
}
