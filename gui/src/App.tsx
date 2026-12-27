// SPDX-License-Identifier: Apache-2.0
// The GUI: the ECUs under test and the network on the left, the Trace in the
// middle, consoles and notes below. It only displays the Workspace's state and
// sends commands; netsim does the rest (adr/0003).
import { useCallback, useEffect, useRef, useState } from "react";
import { api, ApiError, connect } from "./api";
import { EcuList } from "./components/EcuList";
import { FilePicker, type PickerRequest } from "./components/FilePicker";
import { LogPanel } from "./components/LogPanel";
import { TraceView } from "./components/TraceView";
import { apply, connected, NOTHING, type Held } from "./events";
import { clockText, TraceStore } from "./trace";
import type { Pace } from "./types";

const trace = new TraceStore();

export function App() {
  const [held, setHeld] = useState<Held>(NOTHING);
  const heldRef = useRef(held);
  const [up, setUp] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [picker, setPicker] = useState<PickerRequest | null>(null);

  useEffect(() => {
    const update = (next: Held) => {
      heldRef.current = next;
      setHeld(next);
    };
    return connect({
      state: (state) => update(connected(heldRef.current, state, trace)),
      batch: (events) => {
        const next = apply(heldRef.current, events, trace);
        if (next !== null) update(next);
      },
      connected: setUp,
    });
  }, []);

  /** Runs a command; its answer is the new state (the events bring it too). */
  const run = useCallback(async (command: () => Promise<unknown>) => {
    try {
      setError(null);
      await command();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : String(e));
    }
  }, []);

  const state = held.state;
  if (state === null) {
    return <div className="loading">{up ? "Loading…" : "Connecting to netsim…"}</div>;
  }
  const simulation = state.simulation?.state ?? "stopped";
  const saveAs = () =>
    setPicker({
      title: "Save the Simulation as",
      kinds: ["simulation"],
      save: state.file ? state.file.split("/").pop() : "simulation.sim.json",
      onPick: (p) => run(() => api.save(p)),
    });
  const running = state.running;
  const empty = state.setup.ecus.length + state.setup.connections.length === 0;

  return (
    <div className="app">
      <header className="bar">
        <span className="brand">netsim</span>
        <span className="muted">
          {state.network ? `network ${state.network.name} · ${state.network.contributors.join(", ")}` : "no network"}
        </span>
        <span className={`badge state-${simulation}`}>{simulation}</span>
        {!up && <span className="badge state-failed">disconnected</span>}
        {state.clock && <span className="clock">{clockText(state.clock)}</span>}
        {state.clock?.waits_for && (
          <span className="badge state-closed" title="it has not finished its Step: at a breakpoint, say. The Simulation goes on once it has.">
            waits for {state.clock.waits_for}
          </span>
        )}
        {state.simulation_time && (
          <select value={state.pace} onChange={(e) => run(() => api.setPace(e.target.value as Pace))} aria-label="pace" title="It never changes the Trace.">
            <option value="real_time">at most real time</option>
            <option value="fastest">as fast as possible</option>
          </select>
        )}
        <span className="grow" />
        <span className="muted file" title={state.file ?? ""}>
          {state.file ? state.file.split("/").pop() : "unsaved Simulation"}
        </span>
        <button disabled={running} onClick={() => setPicker({ title: "Open a Simulation file", kinds: ["simulation"], onPick: (p) => run(() => api.open(p)) })}>
          Open…
        </button>
        <button onClick={() => (state.file ? run(() => api.save()) : saveAs())} disabled={empty}>
          Save
        </button>
        <button onClick={saveAs} disabled={empty}>
          Save as…
        </button>
        {running ? (
          <button className="primary stop" onClick={() => run(api.stop)} disabled={simulation === "stopping"}>
            Stop
          </button>
        ) : (
          <button className="primary" onClick={() => run(api.start)} disabled={state.problem !== null} title={state.problem ?? ""}>
            Start
          </button>
        )}
      </header>
      {error && (
        <div className="error" role="alert">
          {error}
          <button className="link" onClick={() => setError(null)}>
            dismiss
          </button>
        </div>
      )}
      <div className="body">
        <EcuList state={state} run={run} pick={setPicker} />
        <main className="main">
          <TraceView trace={trace} units={state.network?.units ?? {}} />
          <LogPanel consoles={held.consoles} notes={held.notes} />
        </main>
      </div>
      {picker && <FilePicker request={picker} onClose={() => setPicker(null)} />}
    </div>
  );
}
