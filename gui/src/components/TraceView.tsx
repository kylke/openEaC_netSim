// SPDX-License-Identifier: Apache-2.0
// The Trace: a virtualized table (only the visible rows are in the page), its
// filters, pause, follow and export, and the details of the selected Frame.
import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { filtered, idText, NO_FILTER, numberText, signalsText, timeText, type Filter, type TraceStore } from "../trace";
import type { Entry } from "../types";

const ROW = 24;

interface Props {
  trace: TraceStore;
  units: Record<string, string>;
  exportUrl: string;
}

export function TraceView({ trace, units, exportUrl }: Props) {
  const version = useSyncExternalStore(trace.subscribe, trace.getVersion);
  const [filter, setFilter] = useState<Filter>(NO_FILTER);
  const [paused, setPaused] = useState<readonly Entry[] | null>(null);
  const [follow, setFollow] = useState(true);
  const [selected, setSelected] = useState<Entry | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  const source = paused ?? trace.entries;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const rows = useMemo(() => filtered(source, filter), [source, filter, paused === null ? version : 0]);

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
          <option value="all">rx and tx</option>
          <option value="rx">rx: from ECUs under test</option>
          <option value="tx">tx: from the Rest of Bus</option>
        </select>
        <label className="small">
          <input type="checkbox" checked={filter.problemsOnly} onChange={(e) => setFilter({ ...filter, problemsOnly: e.target.checked })} /> problems only
        </label>
        <span className="grow" />
        <span className="muted small">
          {rows.length.toLocaleString()}
          {rows.length !== source.length && ` of ${source.length.toLocaleString()}`} Frames
        </span>
        <button onClick={() => setPaused(paused ? null : trace.entries.slice())}>{paused ? "Resume" : "Pause"}</button>
        <button onClick={() => setFollow(true)} disabled={follow}>
          Follow
        </button>
        <button onClick={() => trace.clear()}>Clear</button>
        <a className="button" href={exportUrl} download="trace.jsonl">
          Export
        </a>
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
                <span className={`num clock-${time.clock}`} title={time.clock === "ecu" ? "ECU time" : "host time"}>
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
