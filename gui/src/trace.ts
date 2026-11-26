// SPDX-License-Identifier: Apache-2.0
// The Trace as the browser holds it: a bounded store that React reads through
// useSyncExternalStore, filters, and the text of its cells. No React here.
import type { Entry } from "./types";

export const MAX_ENTRIES = 100_000; // as many as the server keeps

export class TraceStore {
  private items: Entry[] = [];
  private listeners = new Set<() => void>();
  version = 0;
  generation = 0; // bumped by clear(): a paused view of an older generation is gone

  constructor(readonly max = MAX_ENTRIES) {}

  get entries(): readonly Entry[] {
    return this.items;
  }

  add(entries: Entry[]): void {
    if (entries.length === 0) return;
    for (const e of entries) this.items.push(e);
    // Trim in steps, not on every add: one copy per max/10 entries.
    if (this.items.length > this.max + this.max / 10) this.items = this.items.slice(this.items.length - this.max);
    this.changed();
  }

  clear(): void {
    this.items = [];
    this.generation++;
    this.changed();
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getVersion = (): number => this.version;

  private changed(): void {
    this.version++;
    for (const listener of this.listeners) listener();
  }
}

export interface Filter {
  text: string; // Frame name, id (0x120 or 120), Signal name, ECU, problem; words must all match
  dir: "all" | "rx" | "tx";
  problemsOnly: boolean;
}

export const NO_FILTER: Filter = { text: "", dir: "all", problemsOnly: false };

export function matches(e: Entry, filter: Filter): boolean {
  if (filter.dir !== "all" && e.dir !== filter.dir) return false;
  if (filter.problemsOnly && !e.problem) return false;
  const words = filter.text.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const hay = [e.name ?? "", idText(e), e.id.toString(16), e.bus, e.ecu ?? "", e.problem ?? "", ...Object.keys(e.signals)]
    .join(" ")
    .toLowerCase();
  return words.every((w) => hay.includes(w));
}

export function filtered(entries: readonly Entry[], filter: Filter): readonly Entry[] {
  if (filter.dir === "all" && !filter.problemsOnly && !filter.text.trim()) return entries;
  return entries.filter((e) => matches(e, filter));
}

export function idText(e: Entry): string {
  return "0x" + e.id.toString(16).padStart(e.extended ? 8 : 3, "0");
}

/** As netsim's CLI prints physical values: no float noise (0.01 * 5000 is 50). */
export function numberText(value: number | string): string {
  if (typeof value === "string") return value;
  if (Number.isInteger(value)) return String(value);
  return String(Number(value.toPrecision(10)));
}

/** ECU time for rx (the one to judge its periods in), host time for tx and
 * for an rx Frame without ECU time: labelled as such. */
export function timeText(e: Entry): { clock: "ecu" | "host"; text: string } {
  const ecu = e.dir === "rx" && e.time_us !== null;
  return { clock: ecu ? "ecu" : "host", text: ((ecu ? e.time_us! : e.host_us) / 1e6).toFixed(6) };
}

/** The Trace shown, as netsim's --format jsonl writes it. */
export function jsonLines(entries: readonly Entry[]): string {
  return entries.map((e) => JSON.stringify(e) + "\n").join("");
}

export function signalsText(e: Entry, units: Record<string, string>): string {
  if (e.name === null) return e.data || "-";
  return Object.entries(e.physical)
    .map(([name, value]) => `${name}=${numberText(value)}${units[name] ? " " + units[name] : ""}`)
    .join("  ");
}
