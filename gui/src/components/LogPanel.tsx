// SPDX-License-Identifier: Apache-2.0
// Each ECU under test's console, and netsim's notes.
import { useEffect, useRef, useState } from "react";

interface Props {
  consoles: Record<string, string[]>;
  notes: { seq: number; text: string }[];
}

export function LogPanel({ consoles, notes }: Props) {
  const tabs = ["notes", ...Object.keys(consoles)];
  const [tab, setTab] = useState("notes");
  const current = tabs.includes(tab) ? tab : "notes";
  const lines = current === "notes" ? notes.map((n) => n.text) : consoles[current];
  const box = useRef<HTMLPreElement>(null);
  const atBottom = useRef(true); // a reader scrolled up stays where they are
  useEffect(() => {
    const el = box.current;
    if (el && atBottom.current) el.scrollTop = el.scrollHeight;
  }, [lines, current]);

  return (
    <section className="log">
      <div className="tabs" role="tablist">
        {tabs.map((t) => (
          <button key={t} role="tab" aria-selected={t === current} className={t === current ? "tab on" : "tab"} onClick={() => setTab(t)}>
            {t === "notes" ? "Notes" : `${t} console`}
          </button>
        ))}
      </div>
      <pre
        className="log-lines"
        ref={box}
        onScroll={(e) => {
          const el = e.currentTarget;
          atBottom.current = el.scrollTop + el.clientHeight >= el.scrollHeight - 20;
        }}
      >
        {lines.join("\n")}
      </pre>
    </section>
  );
}
