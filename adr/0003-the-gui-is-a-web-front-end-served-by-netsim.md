<!-- SPDX-License-Identifier: Apache-2.0 -->

---
status: accepted; amended by 0004 (the server moves to Rust)
---

# The GUI is a web front end that netsim serves on 127.0.0.1

Customers want a GUI to add their ECUs under test, start a Simulation and watch its Trace, on Linux and on WSL 2. A CAN bus at 500 kbit/s carries up to about 4000 Frames per second. The GUI must keep up with that, and it must stay apart from the core: the CLI and the GUI are two front ends of one Simulation (CLAUDE.md).

## Decisions

[ADR 0004](0004-netsim-is-a-rust-workspace-its-core-is-the-api.md) moves the server and the core to Rust (axum), with the same API and the same front end. What follows describes the Python server, as decided; since step 7 of the plan the Rust server is the only one, and [The GUI server](../docs/design/gui-server.md) describes it.

- **A browser shows the GUI, and `netsim gui` serves it** on `127.0.0.1` (port 7420 by default), from Python's standard library (`http.server`). On WSL 2 the Windows browser reaches it without setup.
- **The core stays in one Python process.** The server is a thin adapter: HTTP requests become calls on the Workspace (the Simulation setup the GUI edits, and the Simulation made from it). The Simulation's events reach the browser as Server-Sent Events, in batches of up to 50 ms. Decoding stays in Python, and the browser only displays.
- **History for late browsers.** The Workspace keeps the last 100,000 Trace entries, 500 notes and the last 500 console lines of each ECU Application, each with its event's sequence number. A browser that opens or reconnects gets what it missed (`Last-Event-ID`), then the live events; a console that lost lines the browser missed says so. A new Simulation, or a new `netsim gui`, resets the browsers' views. The Trace can be exported as JSON lines.
- **Only this machine.** The server listens on `127.0.0.1`. It refuses a `Host` or an `Origin` that is not its own, which stops DNS rebinding and other web sites. Every API call carries a random token, printed in the URL's fragment, which no request carries to a server. This matters because a manifest's command is a program that netsim runs.
- **Files are picked by path, on the server.** A browser does not give a picked file's path, and manifests are read relative to their own folder. So the GUI browses folders through the API (`/api/browse`).
- **The front end is React + TypeScript, built with Vite** (in `gui/`). The built files go into the Python package, so customers never need Node. The GUI adds no Python dependency, so `starlark-pyo3` stays the only one, and openEaC's Black-box Tests never import `netsim.gui`.

## Considered Options

- **Tauri (a desktop window around the same front end)**: it needs Rust, Node and webkit2gtk to build, and WSLg on WSL. The Python core would have to be a bundled "sidecar" process, which means two processes and an IPC layer, only for a native window. It remains possible later, around the same front end.
- **Qt (PySide6)**: a native window, but about 200 MB to install, a dependency, and WSLg on WSL.
- **Tkinter**: in the standard library, but it looks dated, needs WSLg on WSL, and nothing in it keeps the GUI code out of the core.
- **WebSockets instead of Server-Sent Events**: the standard library has no WebSocket server. Commands go over plain HTTP requests, so only the server-to-browser direction needs streaming.

## Consequences

- Anyone with the token can make netsim run the commands of the ECU Manifests they point it at. The token is printed only to the terminal that started `netsim gui`.
- Several browsers may watch one Workspace. They all see the same state, and any of them can change it.
