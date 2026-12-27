// SPDX-License-Identifier: Apache-2.0
// The Trace: a virtualized table (only the visible rows are in the page), its
// filters, pause, follow and export, and the details of the selected Frame.
import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { filtered, idText, jsonLines, NO_FILTER, numberText, signalsText, timeText, type Filter, type TraceStore } from "../trace";
import type { Entry } from "../types";

const ROW = 24;

interface Props {
  trace: TraceStore;
  units: Record<string, string>;
}

function download(name: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: "application/x-ndjson" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

export function TraceView({ trace, units }: Props) {
  const version = useSyncExternalStore(trace.subscribe, trace.getVersion);
  const [filter, setFilter] = useState<Filter>(NO_FILTER);
  const [paused, setPaused] = useState<{ entries: readonly Entry[]; generation: number } | null>(null);
  const [follow, setFollow] = useState(true);
  const [selected, setSelected] = useState<Entry | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  // A Clear, or a new Simulation, ends a pause: what it showed is gone.
  const live = paused === null || paused.generation !== trace.generation;
  const source = live ? trace.entries : paused.entries;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const rows = useMemo(() => filtered(source, filter), [source, filter, live ? version : 0]);

  const virtualizer = useVirtualizer({ count: rows.length, getScrollElement: () => scroller.current, estimateSize: () => ROW, overscan: 30 });

  useEffect(() => {
    if (follow && rows.length > 0) virtualizer.scrollToIndex(rows.length - 1, { align: "end" });
  }, [follow, rows.length, virtualizer]);

  const onScroll = () => {
    const el = scroller.current;
    if (el) setFollow(el.scrollTop + el.clientHeight >= el.scrollHeight - ROW * 2);
  };

  return (
    <section className="trace">
      <div className="toolbar">
        <input
          className="filter"
          placeholder="Filter: Frame, id, Signal, ECU, problem"
          value={filter.text}
          onChange={(e) => setFilter({ ...filter, text: e.target.value })}
          aria-label="filter"
          spellCheck={false}
        />
        <select value={filter.dir} onChange={(e) => setFilter({ ...filter, dir: e.target.value as Filter["dir"] })} aria-label="direction">
          <option value="all">all directions</option>
          <option value="rx">rx: from ECUs under test</option>
          <option value="tx">tx: from the Rest of Bus</option>
          <option value="ext">ext: from outside tools</option>
        </select>
        <label className="small">
          <input type="checkbox" checked={filter.problemsOnly} onChange={(e) => setFilter({ ...filter, problemsOnly: e.target.checked })} /> problems only
        </label>
        <span className="grow" />
        <span className="muted small">
          {rows.length.toLocaleString()}
          {rows.length !== source.length && ` of ${source.length.toLocaleString()}`} Frames
        </span>
        <button onClick={() => setPaused(live ? { entries: trace.entries.slice(), generation: trace.generation } : null)}>{live ? "Pause" : "Resume"}</button>
        <button onClick={() => setFollow(true)} disabled={follow}>
          Follow
        </button>
        <button onClick={() => trace.clear()} title="Clears this view; netsim keeps its history for other browsers">
          Clear
        </button>
        <button onClick={() => download("trace.jsonl", jsonLines(rows))} disabled={rows.length === 0} title="The Frames shown, as JSON lines (--format jsonl)">
          Export
        </button>
      </div>
      <div className="trace-head row-grid" role="row">
        <span>time (s)</span>
        <span>dir</span>
        <span>bus</span>
        <span>ECU</span>
        <span>id</span>
        <span>Frame</span>
        <span>Signals</span>
      </div>
      <div className="trace-rows" ref={scroller} onScroll={onScroll} role="table" aria-label="Trace">
        <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
          {virtualizer.getVirtualItems().map((item) => {
            const e = rows[item.index];
            const time = timeText(e);
            return (
              <div
                key={item.key}
                role="row"
                className={`row-grid trace-row ${e.dir} ${e.problem ? "has-problem" : ""} ${e === selected ? "selected" : ""}`}
                style={{ position: "absolute", top: 0, left: 0, right: 0, height: ROW, transform: `translateY(${item.start}px)` }}
                onClick={() => setSelected(e)}
              >
                <span className={`num clock-${time.clock}`} title={`${time.clock === "ecu" ? "ECU" : time.clock} time`}>
                  {time.text}
                </span>
                <span className="dir">{e.dir}</span>
                <span>{e.bus}</span>
                <span>{e.ecu ?? ""}</span>
                <span className="num">{idText(e)}</span>
                <span>{e.name ?? "?"}</span>
                <span className="signals">
                  {signalsText(e, units)}
                  {e.problem && <span className="problem"> [{e.problem}]</span>}
                </span>
              </div>
            );
          })}
        </div>
      </div>
      {selected && <Details entry={selected} units={units} onClose={() => setSelected(null)} />}
    </section>
  );
}

function Details({ entry, units, onClose }: { entry: Entry; units: Record<string, string>; onClose: () => void }) {
  const time = timeText(entry);
  return (
    <div className="details">
      <div className="row">
        <strong>
          {entry.name ?? "unknown Frame"} {idText(entry)}
        </strong>
        <span className="muted small">
          {entry.dir} on {entry.bus}
          {entry.ecu ? ` from ${entry.ecu}` : ""} · {time.clock} time {time.text} s · data {entry.data || "-"}
        </span>
        <span className="grow" />
        <button className="link" onClick={onClose}>
          close
        </button>
      </div>
      {entry.problem && <div className="problem small">{entry.problem}</div>}
      <table className="signals-table">
        <thead>
          <tr>
            <th>Signal</th>
            <th>raw</th>
            <th>physical</th>
          </tr>
        </thead>
        <tbody>
          {Object.entries(entry.signals).map(([name, raw]) => (
            <tr key={name}>
              <td>{name}</td>
              <td className="num">{raw}</td>
              <td className="num">
                {numberText(entry.physical[name])}
                {units[name] ? ` ${units[name]}` : ""}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
