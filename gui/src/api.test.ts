// SPDX-License-Identifier: Apache-2.0
// The API calls (docs/design/gui-front-end.md): the token is read from the
// page URL's fragment and sent back with every call; an error answer becomes
// an ApiError with the server's text.
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

type Api = typeof import("./api");
let mod: Api;
const sent: { url: string; init: RequestInit }[] = [];
let answer: () => Response;

beforeAll(async () => {
  vi.stubGlobal("window", { location: { hash: "#token=Ab-_9z" } });
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    sent.push({ url, init });
    return answer();
  });
  mod = await import("./api"); // reads the token when loaded
});

afterAll(() => {
  vi.unstubAllGlobals();
});

const last = () => sent[sent.length - 1];
const header = (name: string) => (last().init.headers as Record<string, string>)[name];

describe("the token", () => {
  it("is read from the fragment", () => {
    expect(mod.tokenFrom("#token=Ab-_9z")).toBe("Ab-_9z");
    expect(mod.tokenFrom("#x=1&token=t")).toBe("t");
    expect(mod.tokenFrom("token=t")).toBe("t");
    expect(mod.tokenFrom("")).toBe("");
    expect(mod.tokenFrom("#x=1")).toBe("");
  });

  it("is sent with every call, with a JSON type only for a body", async () => {
    answer = () => new Response(JSON.stringify({ seq: 1 }), { status: 200 });
    expect(await mod.api.state()).toEqual({ seq: 1 });
    expect([last().url, last().init.method, header("X-Netsim-Token"), header("Content-Type")]).toEqual(["/api/state", "GET", "Ab-_9z", undefined]);
    await mod.api.setAttach(2, true);
    expect([last().url, last().init.method, last().init.body, header("X-Netsim-Token"), header("Content-Type")]).toEqual([
      "/api/ecus/2",
      "PATCH",
      '{"attach":true}',
      "Ab-_9z",
      "application/json",
    ]);
  });
});

describe("a call", () => {
  it("sends a path to browse encoded, and saves without a path as {}", async () => {
    answer = () => new Response("{}", { status: 200 });
    await mod.api.browse("/a b/&c");
    expect(last().url).toBe("/api/browse?path=%2Fa%20b%2F%26c");
    await mod.api.save();
    expect(last().init.body).toBe("{}");
  });

  it("throws the server's error text, or the status when the answer is not JSON", async () => {
    answer = () => new Response(JSON.stringify({ error: "no such ECU" }), { status: 400 });
    await expect(mod.api.removeEcu(7)).rejects.toThrow(new mod.ApiError("no such ECU"));
    answer = () => new Response("<html>", { status: 502, statusText: "Bad Gateway" });
    await expect(mod.api.state()).rejects.toThrow(new mod.ApiError("502 Bad Gateway"));
  });
});
