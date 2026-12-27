// SPDX-License-Identifier: Apache-2.0
// The Trace as the browser holds it: a bounded store that React reads through
// useSyncExternalStore, filters, and the text of its cells. No React here.
import type { Clock, Entry } from "./types";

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
  dir: "all" | "rx" | "tx" | "ext";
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

/** As netsim's CLI prints physical values: integers as they are, others as
 * Python's "%.10g" (no float noise: 0.01 * 5000 is 50; 5e-05, 1.23456789e+12). */
export function numberText(value: number | string): string {
  if (typeof value === "string") return value;
  if (Number.isInteger(value)) return String(value);
  return formatG(value, 10);
}

/** Python's "%.<precision>g": `precision` significant digits, the exact value
 * rounded half to even (toPrecision rounds a tie up), trailing zeros dropped;
 * in exponent form below 1e-4 and from 10^precision on. */
export function formatG(value: number, precision: number): string {
  if (!Number.isFinite(value)) return Number.isNaN(value) ? "nan" : value > 0 ? "inf" : "-inf";
  if (value === 0) return Object.is(value, -0) ? "-0" : "0";
  const sign = value < 0 ? "-" : "";
  // 101 digits: exact for every tie, which needs no more than precision + 1
  const [mantissa, exponent] = Math.abs(value).toExponential(100).split("e");
  const all = mantissa.replace(".", "");
  let exp = Number(exponent);
  let digits = all.slice(0, precision);
  const rest = all.slice(precision);
  const odd = Number(digits[precision - 1]) % 2 === 1;
  if (rest[0] > "5" || (rest[0] === "5" && (/[1-9]/.test(rest.slice(1)) || odd))) {
    let carry = digits.length - 1;
    while (carry >= 0 && digits[carry] === "9") carry--;
    if (carry < 0) {
      digits = "1" + "0".repeat(precision - 1);
      exp += 1;
    } else {
      digits = digits.slice(0, carry) + String(Number(digits[carry]) + 1) + "0".repeat(precision - 1 - carry);
    }
  }
  digits = digits.replace(/0+$/, "");
  if (exp < -4 || exp >= precision) {
    const head = digits[0] + (digits.length > 1 ? "." + digits.slice(1) : "");
    return `${sign}${head}e${exp < 0 ? "-" : "+"}${String(Math.abs(exp)).padStart(2, "0")}`;
  }
  if (exp < 0) return `${sign}0.${"0".repeat(-exp - 1)}${digits}`;
  const whole = digits.slice(0, exp + 1).padEnd(exp + 1, "0");
  const fraction = digits.slice(exp + 1);
  return sign + whole + (fraction ? "." + fraction : "");
}

/** In simulation time, that time, for every Frame. Otherwise ECU time for rx
 * (the one to judge its periods in), host time for tx, ext and for an rx Frame
 * without ECU time. Labelled as such. */
export function timeText(e: Entry): { clock: "simulation" | "ecu" | "host"; text: string } {
  const text = (us: number) => (us / 1e6).toFixed(6);
  if (e.sim_us !== undefined) return { clock: "simulation", text: text(e.sim_us) };
  if (e.dir === "rx" && e.time_us !== null) return { clock: "ecu", text: text(e.time_us) };
  return { clock: "host", text: text(e.host_us ?? 0) };
}

/** Where the clock is, and how fast it goes: "12.3 s, 0.98 × real time". */
export function clockText(clock: Clock): string {
  const at = `${(clock.time_us / 1e6).toFixed(1)} s`;
  return clock.speed === null ? at : `${at}, ${clock.speed.toFixed(clock.speed < 10 ? 2 : 0)} × real time`;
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
