// SPDX-License-Identifier: Apache-2.0
// Picks a file on the machine netsim runs on, through /api/browse: a browser
// does not give a picked file's path, and manifests are read from their folder.
import { useEffect, useState } from "react";
import { api } from "../api";
import type { BrowseEntry, Listing } from "../types";

export interface PickerRequest {
  title: string;
  kinds: BrowseEntry["kind"][];
  save?: string; // a file name to save as: a folder and a name are picked
  value?: boolean; // also ask for a network value
  onPick: (path: string, value?: string) => void;
}

const LAST = "netsim.picker.folder";

function remembered(): string {
  try {
    return localStorage.getItem(LAST) ?? "";
  } catch {
    return "";
  }
}

function remember(folder: string): void {
  try {
    localStorage.setItem(LAST, folder);
  } catch {
    // a private window: nothing remembered
  }
}

export function FilePicker({ request, onClose }: { request: PickerRequest; onClose: () => void }) {
  const [listing, setListing] = useState<Listing | null>(null);
  const [path, setPath] = useState(remembered());
  const [name, setName] = useState(request.save ?? "");
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | null>(null);

  const go = (folder: string, fallback = false): Promise<void> =>
    api
      .browse(folder)
      .then((l) => {
        setListing(l);
        setPath(l.path);
        setError(null);
        remember(l.path);
      })
      .catch((e) => (fallback ? go("") : setError(String(e.message ?? e))));

  useEffect(() => {
    go(path, path !== ""); // a remembered folder that is gone: the folder netsim runs in
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const pick = (file: string) => {
    request.onPick(file, request.value && value.trim() ? value.trim() : undefined);
    onClose();
  };

  const shown = (listing?.entries ?? []).filter((e) => e.kind === "folder" || request.kinds.includes(e.kind));

  return (
    <div className="modal-back" onClick={onClose}>
      <div className="modal" role="dialog" aria-label={request.title} onClick={(e) => e.stopPropagation()}>
        <h2>{request.title}</h2>
        <form
          className="row"
          onSubmit={(e) => {
            e.preventDefault();
            go(path);
          }}
        >
          <input className="grow" value={path} onChange={(e) => setPath(e.target.value)} aria-label="folder" spellCheck={false} />
          <button type="submit">Go</button>
          <button type="button" disabled={!listing?.parent} onClick={() => listing?.parent && go(listing.parent)}>
            Up
          </button>
        </form>
        {error && <div className="problem small">{error}</div>}
        <ul className="files">
          {shown.length === 0 && <li className="muted">nothing to pick here</li>}
          {shown.map((e) => (
            <li key={e.path}>
              <button className={`file kind-${e.kind}`} onClick={() => (e.kind === "folder" ? go(e.path) : request.save ? setName(e.name) : pick(e.path))}>
                {e.kind === "folder" ? "📁 " : "📄 "}
                {e.name}
              </button>
            </li>
          ))}
        </ul>
        {request.value && (
          <label className="row small">
            network value <input value={value} onChange={(e) => setValue(e.target.value)} placeholder="its only one" />
          </label>
        )}
        <div className="row">
          {request.save && <input className="grow" value={name} onChange={(e) => setName(e.target.value)} aria-label="file name" />}
          <span className="grow" />
          <button onClick={onClose}>Cancel</button>
          {request.save && (
            <button className="primary" disabled={!name || !listing} onClick={() => listing && pick(`${listing.path}/${name}`)}>
              Save
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
