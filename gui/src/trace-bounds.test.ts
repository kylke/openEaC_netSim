// SPDX-License-Identifier: Apache-2.0
// The Trace store's bound and the digits of its numbers
// (docs/design/gui-front-end.md, The Trace store and Display rules).
import { describe, expect, it } from "vitest";
import { numberText, TraceStore } from "./trace";
import type { Entry } from "./types";

const entries = (from: number, count: number) => Array.from({ length: count }, (_, i) => ({ dir: "tx", host_us: from + i }) as Entry);

describe("the Trace store", () => {
  it("keeps up to 110 % of its bound, then only the newest bound's worth", () => {
    const store = new TraceStore(100);
    store.add(entries(0, 110));
    expect(store.entries.length).toBe(110); // not trimmed yet
    store.add(entries(110, 1));
    expect(store.entries.length).toBe(100);
    expect([store.entries[0].host_us, store.entries[99].host_us]).toEqual([11, 110]);
  });
});

describe("a physical number", () => {
  it("has 10 significant digits, as the command line's %.10g", () => {
    expect(numberText(1.23456789012)).toBe("1.23456789");
    expect(numberText(123456.789012)).toBe("123456.789");
    expect(numberText(-0.000123456789012)).toBe("-0.000123456789");
  });
});
