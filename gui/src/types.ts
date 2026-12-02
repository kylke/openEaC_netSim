// SPDX-License-Identifier: Apache-2.0
// What netsim's GUI server sends (rust/netsim/src/gui/workspace.rs; docs/design/simulation.md#events).

export interface Entry {
  dir: "rx" | "tx";
  bus: string;
  ecu: string | null; // the ECU under test that sent an rx Frame
  id: number;
  extended: boolean;
  name: string | null; // null: not in the network
  time_us: number | null; // ECU time (rx)
  host_us: number; // host time since the Simulation started
  data: string; // hex
  signals: Record<string, number>;
  physical: Record<string, number | string>;
  problem: string | null;
}

export type EcuState = "stopped" | "starting" | "running" | "closed" | "exited" | "failed";

export interface RunningEcu {
  application: string;
  ecu: string;
  manifest: string;
  attach: boolean;
  buses: string[];
  state: EcuState;
  reason: string | null;
  failure: string | null;
  frames_sent_by: "ecu" | "rest_of_bus" | null;
  ended_mid_run: boolean; // it ran, then ended: its Frames are no longer sent
  dropped: Record<string, number>; // bus -> Frames dropped to it: it did not read them
}

/** How the Rest of Bus keeps up with the host clock. */
export interface Timing {
  late_ms: number; // its most late periodic send, over the last second
  skipped: number; // periodic sends skipped since the start: the host fell more than a period behind
}

export interface SetupEcu {
  index: number;
  manifest: string;
  attach: boolean;
  application?: string;
  ecu?: string;
  buses?: string[];
  command?: string[] | null;
  problem: string | null;
}

export interface NetworkInfo {
  name: string;
  contributors: string[];
  buses: string[];
  ecus: string[];
  frames: { bus: string; id: number; name: string; sender: string; length: number }[];
  units: Record<string, string>;
}

export interface State {
  file: string | null;
  setup: {
    network: { file: string | null; value: string | null };
    rest_of_bus: boolean;
    ecus: SetupEcu[];
  };
  problem: string | null;
  network: NetworkInfo | null;
  simulation: { state: "starting" | "running" | "stopping" | "stopped"; ecus: RunningEcu[]; timing: Timing | null } | null;
  running: boolean;
  seq: number;
}

export type Event =
  | { seq: number; type: "trace"; entry: Entry }
  | { seq: number; type: "note"; application: string | null; text: string }
  | { seq: number; type: "console"; application: string; line: string; gap?: true } // gap: lines missed are gone
  | { seq: number; type: "state"; state: State }
  | { seq: number; type: "reset" }
  | { seq: number; type: "simulation"; state: string }
  | ({ seq: number; type: "timing" } & Timing)
  | ({ seq: number; type: "ecu" } & RunningEcu);

export interface BrowseEntry {
  name: string;
  path: string;
  kind: "folder" | "manifest" | "simulation" | "network";
}

export interface Listing {
  path: string;
  parent: string | null;
  entries: BrowseEntry[];
}
