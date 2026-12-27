// SPDX-License-Identifier: Apache-2.0
// netsim's GUI API (rust/netsim/src/gui/server.rs; docs/design/gui-server.md). The token comes in the URL's
// fragment (#token=...), which no request carries: every call sends it back.
import type { Event, Listing, Pace, State } from "./types";

export function tokenFrom(hash: string): string {
  return new URLSearchParams(hash.replace(/^#/, "")).get("token") ?? "";
}

const token = tokenFrom(window.location.hash);

export class ApiError extends Error {}

export async function call(method: string, path: string, body?: unknown): Promise<State> {
  const response = await fetch(path, {
    method,
    headers: { "X-Netsim-Token": token, ...(body !== undefined ? { "Content-Type": "application/json" } : {}) },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const data = await response.json().catch(() => ({ error: `${response.status} ${response.statusText}` }));
  if (!response.ok) throw new ApiError(data.error ?? `${response.status}`);
  return data;
}

export const api = {
  state: () => call("GET", "/api/state"),
  addEcu: (manifest: string, attach = false) => call("POST", "/api/ecus", { manifest, attach }),
  removeEcu: (index: number) => call("DELETE", `/api/ecus/${index}`),
  setAttach: (index: number, attach: boolean) => call("PATCH", `/api/ecus/${index}`, { attach }),
  setNetwork: (file: string | null, value: string | null) => call("PUT", "/api/network", { file, value }),
  setRestOfBus: (enabled: boolean) => call("PUT", "/api/rest-of-bus", { enabled }),
  setSimulationTime: (enabled: boolean) => call("PUT", "/api/simulation-time", { enabled }),
  setPace: (pace: Pace) => call("PUT", "/api/pace", { pace }),
  open: (path: string) => call("POST", "/api/open", { path }),
  save: (path?: string) => call("POST", "/api/save", path ? { path } : {}),
  start: () => call("POST", "/api/start", {}),
  stop: () => call("POST", "/api/stop", {}),
  browse: (path: string) => call("GET", `/api/browse?path=${encodeURIComponent(path)}`) as unknown as Promise<Listing>,
};

/** Server-Sent Events: the Workspace's state, then batches of events. The
 * browser reconnects by itself, with the last batch's id: the server sends
 * what was missed. */
export function connect(handlers: {
  state: (state: State) => void;
  batch: (events: Event[]) => void;
  connected: (up: boolean) => void;
}): () => void {
  const source = new EventSource(`/api/events?token=${encodeURIComponent(token)}`);
  source.addEventListener("state", (e) => handlers.state(JSON.parse((e as MessageEvent).data)));
  source.addEventListener("batch", (e) => handlers.batch(JSON.parse((e as MessageEvent).data)));
  source.onopen = () => handlers.connected(true);
  source.onerror = () => handlers.connected(false);
  return () => source.close();
}
