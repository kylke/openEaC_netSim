// SPDX-License-Identifier: Apache-2.0
// The ECUs under test (added by their ECU Manifests), the network, the Rest of Bus.
import { api } from "../api";
import type { RunningEcu, State } from "../types";
import type { PickerRequest } from "./FilePicker";

interface Props {
  state: State;
  run: (command: () => Promise<unknown>) => void;
  pick: (request: PickerRequest) => void;
}

export function EcuList({ state, run, pick }: Props) {
  const running = state.running;
  const live = new Map<string, RunningEcu>((state.simulation?.ecus ?? []).map((e) => [e.manifest, e]));
  const network = state.setup.network;

  return (
    <aside className="side">
      <section>
        <h2>ECUs under test</h2>
        {state.setup.ecus.length === 0 && <p className="muted">Add an ECU under test by its ECU Manifest (*.ecu.json).</p>}
        <ul className="ecus">
          {state.setup.ecus.map((e) => {
            const now = live.get(e.manifest);
            const ecuState = now?.state ?? "stopped";
            return (
              <li key={e.manifest} className="ecu">
                <div className="ecu-head">
                  <strong>{e.application ?? e.manifest.split("/").pop()}</strong>
                  {e.ecu && <span className="muted"> plays {e.ecu}</span>}
                  <span className="grow" />
                  <span className={`badge state-${ecuState}`}>{ecuState}</span>
                </div>
                {e.buses && <div className="muted small">on {e.buses.join(", ")}</div>}
                <div className="muted small path" title={e.manifest}>
                  {e.manifest}
                </div>
                {e.problem && <div className="problem small">{e.problem}</div>}
                {now?.reason && ecuState !== "running" && ecuState !== "stopped" && <div className="problem small">{now.reason}</div>}
                {running && now?.frames_sent_by === "rest_of_bus" && <div className="muted small">its Frames: played by the Rest of Bus</div>}
                {Object.entries(now?.dropped ?? {})
                  .filter(([, n]) => n > 0)
                  .map(([bus, n]) => (
                    <div key={bus} className="problem small" title="it did not read them: the Trace lists them, but it never received them">
                      {bus}: {n} Frames dropped
                    </div>
                  ))}
                {running && now?.ended_mid_run && (
                  <div className="muted small" title="as on a real bus where it died: nothing takes an ECU under test that ends over">
                    its Frames are no longer sent
                  </div>
                )}
                <div className="ecu-actions">
                  <label title={e.command ? "connect to the ECU already running instead of starting it" : "the manifest has no command that starts it"}>
                    <input
                      type="checkbox"
                      checked={e.attach || !e.command}
                      disabled={running || !e.command}
                      onChange={(ev) => run(() => api.setAttach(e.index, ev.target.checked))}
                    />{" "}
                    attach
                  </label>
                  <button className="link" disabled={running} onClick={() => run(() => api.removeEcu(e.index))}>
                    remove
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
        <button
          disabled={running}
          onClick={() => pick({ title: "Add an ECU under test: pick its ECU Manifest", kinds: ["manifest"], onPick: (p) => run(() => api.addEcu(p)) })}
        >
          Add ECU under test…
        </button>
      </section>

      <section>
        <h2>Network</h2>
        <p>
          {state.network ? <strong>{state.network.name}</strong> : <span className="muted">none yet</span>}
          <br />
          <span className="muted small path" title={network.file ?? ""}>
            {network.file ? network.file : "from the ECU Manifests"}
          </span>
        </p>
        <div className="row">
          <button
            disabled={running}
            onClick={() =>
              pick({
                title: "The network of the Simulation (normally the OEM's Network Description)",
                kinds: ["network"],
                value: true,
                onPick: (p, value) => run(() => api.setNetwork(p, value ?? null)),
              })
            }
          >
            Change…
          </button>
          {network.file && (
            <button className="link" disabled={running} onClick={() => run(() => api.setNetwork(null, null))}>
              use the manifests'
            </button>
          )}
        </div>
      </section>

      {state.setup.connections.length > 0 && (
        <section>
          <h2>Outside connections</h2>
          {state.setup.connections.map((c, i) => (
            <p key={i}>
              <strong>{c.kind}</strong> shares {c.buses.map((b) => (b.name === b.bus ? b.bus : `${b.bus} as ${b.name}`)).join(", ")}
              {c.ecus.length > 0 && (
                <>
                  <br />
                  <span className="muted small">played outside: {c.ecus.join(", ")}</span>
                </>
              )}
            </p>
          ))}
        </section>
      )}

      <section>
        <label>
          <input type="checkbox" checked={state.setup.rest_of_bus} disabled={running} onChange={(ev) => run(() => api.setRestOfBus(ev.target.checked))} /> play the
          Rest of Bus
        </label>
        <p className="muted small">Off: only the Trace of the ECUs under test.</p>
        <label>
          <input type="checkbox" checked={state.simulation_time} disabled={running} onChange={(ev) => run(() => api.setSimulationTime(ev.target.checked))} /> run
          in simulation time
        </label>
        <p className="muted small">On: each run gives the same Trace, however busy this computer is.</p>
      </section>

      {state.problem && state.setup.ecus.length + state.setup.connections.length > 0 && (
        <section className="problem small" role="status">
          {state.problem}
        </section>
      )}
    </aside>
  );
}
