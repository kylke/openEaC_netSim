// SPDX-License-Identifier: Apache-2.0
// What netsim's GUI server sends (rust/netsim/src/gui/workspace.rs; docs/design/simulation.md#events).

export interface Entry {
  dir: "rx" | "tx" | "ext";
  bus: string;
  ecu: string | null; // the ECU under test that sent an rx Frame
  id: number;
  extended: boolean;
  name: string | null; // null: not in the network
  time_us: number | null; // ECU time (rx)
  host_us?: number; // host time since the Simulation started
  sim_us?: number; // in simulation time, in place of host_us
  data: string; // hex
  signals: Record<string, number>;
  physical: Record<string, number | string>;
  problem: string | null;
}

/** An outside connection of the setup: shown, not edited. */
export interface SetupConnection {
  kind: string;
  buses: { bus: string; name: string }[]; // name: the bus's name outside
  ecus: string[]; // played outside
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

export type Pace = "real_time" | "fastest";

/** Where the clock of a Simulation in simulation time is. */
export interface Clock {
  time_us: number;
  speed: number | null; // times real time, lately; null when it does not run
  waits_for: string | null; // the ECU Application that has not finished its Step for long
}

export interface State {
  file: string | null;
  setup: {
    network: { file: string | null; value: string | null };
    rest_of_bus: boolean;
    ecus: SetupEcu[];
    connections: SetupConnection[];
  };
  simulation_time: boolean; // the next Simulation runs in simulation time
  pace: Pace;
  clock: Clock | null;
  problem: string | null;
  network: NetworkInfo | null;
  simulation: { state: "starting" | "running" | "stopping" | "stopped"; ecus: RunningEcu[] } | null;
  running: boolean;
  seq: number;
}

export type Event =
  | { seq: number; type: "trace"; entry: Entry }
  | { seq: number; type: "note"; application: string | null; text: string }
  | { seq: number; type: "console"; application: string; line: string; gap?: true } // gap: lines missed are gone
  | { seq: number; type: "state"; state: State }
  | { seq: number; type: "clock"; clock: Clock }
  | { seq: number; type: "reset" }
  | { seq: number; type: "simulation"; state: string }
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
