<!-- SPDX-License-Identifier: Apache-2.0 -->

# The GUI front end

The front end is the page the browser shows ([ADR 0003](../../adr/0003-the-gui-is-a-web-front-end-served-by-netsim.md)). It only displays what netsim sends and sends commands: decoding, states and files stay in netsim. What it looks like and how to use it is in [The GUI](../user/gui.md); this page says how it works.

It is React and TypeScript, built with Vite, in `gui/`. `npm run build` type-checks it, then writes it into `gui/dist/static/`, which git ignores. Building netsim then embeds it (`rust/netsim/build.rs`): `netsim gui` serves it from the binary, so a release binary needs no other file.

## Talking to netsim

- **The token** is read from the page URL's fragment (`#token=…`), and sent back with every API call in the `X-Netsim-Token` header, and as the `token` parameter of the event stream.
- **Commands** are API calls ([The GUI server](gui-server.md#the-api)) with JSON bodies. Their answer is the new state, but the page waits for the `state` event instead, which every browser gets. A refused command shows its `error` in the error bar.
- **Events** come from one `EventSource` on `/api/events`. It reconnects by itself, with the last batch's id, and the server sends what was missed. While it is down, the page shows `disconnected`.

## What the page holds

| Held | Bound | Changed by |
|---|---|---|
| the Workspace's state | | `state` events, and the first state of each connection |
| the Trace | 100,000 entries | `trace` events; emptied by `reset` and by Clear |
| each ECU Application's console | 500 lines | `console` events; emptied by `reset` |
| notes | 500 | `note` events; emptied by `reset` |
| the last `seq` seen | | every event |

### Applying a batch

The events of a batch are applied in order:

- `trace`: its entry is added to the Trace (all of a batch's entries at once, after the batch).
- `reset`: drops the Trace (including the entries of this batch before it), the consoles and the notes.
- `console`: its line is added to its application's console; a gap event adds `[netsim: earlier lines are no longer kept]` instead. Only the last 500 are kept.
- `note`: its text is added to the notes; the last 500 are kept.
- `state`: becomes the state.
- `clock`: replaces the state's `clock`.
- `simulation` and `ecu`: ignored, since the `state` event after them carries the same.

The last `seq` seen becomes the highest of the batch.

### On each connection

The first event of a connection is the state. If its `seq` is **below the last `seq` seen**, the page talks to a new `netsim gui` process: it drops its Trace, consoles and notes (the server also sends a reset). Then the history it missed arrives in batches.

## The Trace store

The Trace is kept outside React, in a store that React reads through `useSyncExternalStore`:

- Adding entries appends them. When the store holds more than 110 % of its bound, it keeps only the newest 100,000: trimming in steps, rather than on every add, copies the list once per 10,000 entries.
- Each change bumps a version, which makes the table render again.
- Clearing bumps a **generation**: a paused view of an older generation is gone.

### Filters

A row is shown when all of these hold:

- the direction is the one chosen (`rx`, `tx`, `ext`, or all);
- with "problems only", it has a problem;
- every word of the filter text (split at spaces, ignoring case) appears in the text made of: its Frame name, its id as `0x…` and as plain hexadecimal, its bus, its ECU, its problem, and the names of its Signals.

### Display rules

- **id**: `0x` and its hexadecimal value, padded to 3 digits, or 8 for an extended id.
- **time**: in seconds with 6 decimals. With a `sim_us` (a Simulation in simulation time): that, labelled "simulation time". For `rx` with a `time_us`: the ECU time, labelled "ECU time". Otherwise: `host_us`, labelled "host time".
- **Signals**: each `Name=<physical>`, with ` <unit>` when the network gives the Signal a unit, separated by two spaces. Numbers: integers as they are, others with 10 significant digits, as the command line does. An unknown Frame shows its data, or `-`. A problem follows in brackets.
- **Export** writes the rows shown, each as one JSON line, as the command line's `--format jsonl` does, into `trace.jsonl`.

### The table

It is virtualized (`@tanstack/react-virtual`): only the rows on screen, plus 30 above and below, are in the page, each 24 px high.

- **Following**: the table scrolls to the last row whenever rows are added. Scrolling ends following unless the view is within two rows of the bottom.
- **Pause** keeps a copy of the Trace as it is; the table shows that copy, filtered, until Resume, or until a Clear or a reset (a new generation) ends the pause.
- Clicking a row shows its details.

## Consoles and notes

One tab for notes, one per ECU Application that printed. A tab scrolls to its newest line when lines come, unless the reader has scrolled more than 20 px up from the bottom.

## Files

The file picker lists folders through `/api/browse`, showing folders and only the kinds of file asked for. It remembers the last folder in the browser's `localStorage` (when it can) and opens there, or at the folder netsim runs in when that folder is gone.

## Testing

The logic (the store, filters, display rules, applying events, connecting) is plain TypeScript, outside the components, and tested with Vitest (`npm test`).

## Dependencies

React, React DOM and `@tanstack/react-virtual` at run time; TypeScript, Vite, its React plugin and Vitest to build and test. Every version is pinned exactly, was at least two weeks old when added, and is installed with `npm ci --ignore-scripts`.

## Working on it

`npm run dev` serves the front end with hot reload on port 5173 and passes `/api` to a `netsim gui` running on port 7420. It rewrites `Host` and `Origin` to that server's, which refuses any other. Open `http://localhost:5173/#token=<the token netsim gui printed>`.
