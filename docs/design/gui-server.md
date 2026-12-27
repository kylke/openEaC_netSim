<!-- SPDX-License-Identifier: Apache-2.0 -->

# The GUI server

`netsim gui` is a front end of the Simulation, like the command line ([ADR 0003](../../adr/0003-the-gui-is-a-web-front-end-served-by-netsim.md)). Two parts, both in the `netsim` binary (`rust/netsim/src/gui/`), never in `netsim-core`:

- the **Workspace**: what the GUI edits and runs, and the history of what happened. No HTTP in it.
- the **server**: an HTTP server on `127.0.0.1` that serves the built front end, and turns API requests into calls on the Workspace and Workspace events into a stream for each browser.

## The Workspace

### What it holds

- A **setup** ([The Simulation](simulation.md#the-setup)): opened from a Simulation file, or made from `netsim gui`'s options. With `--manifest`, those ECUs come after the file's; `--network` replaces the network.
- The **file** it was opened from or last saved to, or none.
- A **preview**: the Simulation the setup makes, not started, made again after every change, to show its network. When the setup cannot make one, the **problem** says why (the error of [making a Simulation](simulation.md#making-a-simulation-from-it)).
- Whether its next Simulation runs in **simulation time** (at first, yes), and its **pace** (at first at most real time). They are not in the Simulation file, and opening one keeps them.
- The current **Simulation**, once started.
- A **history**: the last 100,000 `trace` events, the last 500 `note` events, and, per ECU Application, its last 500 `console` events.

It reads the Simulation's events through a subscription ([Simulations](library-api.md#simulations)) of 262,144 events, which a forwarder thread numbers and delivers. When the Workspace falls that far behind, it loses events and a note says how many. When a Simulation ends, the runner waits for the forwarder before it emits the last `state`, so that `state` comes after the Simulation's last events.

### Editing

The setup can only change while no Simulation runs ("stop the Simulation first"). Each change makes the preview again and emits a `state` event.

| Operation | Effect |
|---|---|
| add an ECU under test (manifest path, attach) | The manifest must load, and must not be under test already ("… is already under test"). It goes last. |
| remove an ECU under test (index) | An index out of range is an error ("no ECU under test 3"). |
| set attach (index, true or false) | |
| set the network (file, value) | An empty file goes back to the manifests' network. An empty value means none. |
| set the Rest of Bus (true or false) | |
| set simulation time (true or false) | When on, the setup's problem also says what cannot run in [simulation time](simulation-time.md#what-it-needs). |
| open (path) | Reads the Simulation file; it becomes the setup and the file. |
| save (path or none) | Writes the setup as a Simulation file to the path, or to the file; with neither, an error ("give the Simulation file to save to"). The path becomes the file. Saving is allowed while running. |

### Running

- **start**: refused while a Simulation runs ("the Simulation is already running"), or when the setup has a problem (that problem). Otherwise it makes a new Simulation from the setup, clears the history, emits a `reset`, and runs the Simulation on a thread of its own, then returns at once. That thread starts the Simulation, waits until it ends (none of its ECUs under test, if it has some, runs any more) or is asked to stop, then stops it, and emits a `state`.
- **set pace** (`real_time` or `fastest`): at any moment, also while a Simulation runs; kept for the next one.
- **stop**: asks that thread to stop and aborts a `start()` in progress; returns at once. Nothing happens when no Simulation runs.
- The Workspace is **running** from start until its Simulation has stopped.
- **close** (when `netsim gui` exits): stop, then wait for that thread.

### A Simulation in simulation time

- **It waits for the browsers**, so that none loses a Frame of the Trace and none is flooded: while a browser has 2000 events waiting, the forwarder stops reading, the subscription (4096 events here) fills, and the clock stands still. A browser gets a batch every 50 ms, so the most it is sent is some 40,000 events a second. One that has taken nothing for 5 s is **left behind**: its stream ends, and it catches up from the history when it connects again. Once `stop` is asked, the forwarder waits for no browser: it takes what is left of the last Step at once.
- **It says where its clock is**: every 200 ms, when that changed, the Workspace emits a `clock` event: the time reached, the speed over the last second, and the ECU Application it waits for, if it has for more than 1 s.

### Its state

`state()` is what the browser shows, sent with every `state` event and every API answer:

```
{"file": path | null,
 "setup": {"network": {"file": path | null, "value": name | null},
           "rest_of_bus": bool,
           "ecus": [{"index", "manifest", "attach",
                     "application", "ecu", "buses", "command": [args] | null,   (when the manifest loads; in simulation time, its `step`'s command)
                     "problem": text | null}],
           "connections": [{"kind", "buses": [{"bus", "name"}], "ecus"}]},    name: the bus's name outside
 "simulation_time": bool, "pace": "real_time" | "fastest",
 "clock": {"time_us": the simulation time reached,
           "speed": times real time | null when it does not run,
           "waits_for": application | null} | null,                       null in host time;
                                                                    the kind of the outside connection when it waits for that
 "problem": text | null,
 "network": {"name", "contributors", "buses", "ecus",
             "frames": [{"bus", "id", "name", "sender", "length"}],   sorted by bus, then id
             "units": {signal: unit}} | null,                         Signals with a linear unit
 "simulation": <the Simulation's info> | null,
 "running": bool,
 "seq": the last event's number}
```

Each ECU's manifest is read again for every state, so a manifest edited on disk shows its new content, or its problem. `network` is the running Simulation's, or the preview's.

### Events and their numbers

The Workspace forwards every Simulation event, and adds three:

- `state` (`state`: the state above), after each edit, each `simulation` or `ecu` event, each start, each stop;
- `clock` (`clock`: the state's), in simulation time, as above;
- `reset`, when a Simulation starts: browsers drop the Trace, consoles and notes they hold.

Each event gets a **sequence number** `seq`, from 1, increasing by one for each event of this `netsim gui` process. Numbering and delivering an event happen under one lock, so every listener gets events in `seq` order, whichever thread emits them. Listeners must only queue them.

### History for a late browser

`history_since(seq)` gives the `trace`, `note` and `console` events kept with a number above `seq`, sorted by number. When some console lines of an ECU Application with numbers above `seq` are no longer kept, that console's events start with a **gap** event `{"type": "console", "application", "line": "…", "gap": true}`, which takes the place of its oldest kept line (so that a browser that keeps as many lines as the server keeps the gap too).

## The server

### Listening

It listens on `127.0.0.1`, port 7420 by default (0 picks a free one), and accepts many connections at once (axum on tokio: each request is handled on a blocking thread, and each event stream has a thread of its own, which writes into the response's body). At start it prints `netsim: GUI at http://127.0.0.1:<port>/#token=<token>` to stderr and opens that URL in the default browser (which may do nothing, as on WSL without a browser bridge). It serves until Ctrl-C or `SIGTERM`, then closes, and closes the Workspace (stopping its Simulation). It logs no requests.

### Who may call

- **Host**: each request must carry `Host: 127.0.0.1:<port>` or `localhost:<port>`; otherwise 403 "unexpected Host". This stops DNS rebinding.
- **Origin**: when a request carries one, it must be `http://127.0.0.1:<port>` or `http://localhost:<port>`; otherwise 403 "unexpected Origin". This stops other web sites.
- **Token**: a random token (18 random bytes, URL-safe base64), made at start. Every request under `/api/` must carry it, in the `X-Netsim-Token` header or the `token` query parameter (the event stream's only way, since `EventSource` sends no headers). It is compared in constant time; otherwise 401 "missing or wrong token: open the URL netsim gui printed". The token is printed only in the URL's **fragment**, which a browser never sends in a request: the page reads it from there.

### Requests and answers

The body of every request is read first, before any answer, so that a connection kept alive never reads its rest as the next request. A `Content-Length` that is not a number gives 400, and one above 1 MiB 413; both close the connection. A request that is not HTTP (a `Content-Length` of `-1`, say) is answered 400 by the HTTP library before netsim sees it.

Every answer has `Content-Type`, `Content-Length` and `X-Content-Type-Options: nosniff`. HTTP/1.1, so connections stay open between requests.

API bodies are JSON objects, sent with `Content-Type: application/json` (otherwise 415); an empty body counts as `{}`. Not JSON, or not an object, gives 400. Errors are answered as `{"error": text}`:

| Status | When |
|---|---|
| 400 | The Workspace refused (an error of a manifest, a network, a Simulation file, or an edit), or a field has the wrong type. |
| 401, 403, 413, 415 | As above. |
| 404 | No such route or file. |
| 405 | A method other than GET or HEAD outside `/api/`. |
| 500 | A bug (a panic): its message goes to stderr, and the error is answered as `"panic: <text>"`. |

### The API

Every route below answers the Workspace's state, except where said.

| Request | Body | Does |
|---|---|---|
| `GET /api/state` | | Nothing: the state. |
| `GET /api/browse?path=P` | | Lists a folder (below); answers the listing. |
| `POST /api/ecus` | `{"manifest": path, "attach": bool}` | Adds an ECU under test. `manifest` must be a non-empty string. |
| `PATCH /api/ecus/<index>` | `{"attach": bool}` | Sets its attach. |
| `DELETE /api/ecus/<index>` | | Removes it. |
| `PUT /api/network` | `{"file": path \| null, "value": name \| null}` | Sets the network; `null` or empty goes back to the manifests'. |
| `PUT /api/rest-of-bus` | `{"enabled": bool}` | Plays the Rest of Bus or not. |
| `PUT /api/simulation-time` | `{"enabled": bool}` | Runs the next Simulation in simulation time or not. |
| `PUT /api/pace` | `{"pace": "real_time" \| "fastest"}` | Sets the pace, at any moment. |
| `POST /api/open` | `{"path": path}` | Opens a Simulation file. |
| `POST /api/save` | `{"path": path}` or `{}` | Saves (to the Workspace's file without a path). |
| `POST /api/start` | | Starts a Simulation. |
| `POST /api/stop` | | Stops it. |
| `GET /api/events?token=T[&after=N]` | | The event stream (below). |
| `GET /api/trace.jsonl` | | Every Trace entry the history holds, one JSON object per line (`application/x-ndjson`, as the attachment `trace.jsonl`, not cached). |

Paths are paths on the machine netsim runs on. Relative ones are relative to the folder `netsim gui` was started in. Booleans are taken as JSON truthiness; `file`, `value` and `path` must be strings when given.

### Browsing

`/api/browse` lets the browser pick files, since a browser cannot give a picked file's path. For `path` (empty: the folder netsim runs in; `~` expands; a file stands for its folder; a NUL character is refused):

```
{"path": absolute folder, "parent": its parent | null at the root,
 "entries": [{"name", "path", "kind": "folder" | "manifest" | "simulation" | "network"}]}
```

Entries are the folder's sub-folders, then its files ending in `.ecu.json` (manifest), `.sim.json` (simulation) or `.star` (network), each group sorted by name ignoring case. Names starting with `.` are left out. A folder that cannot be read gives 400.

### The event stream

`GET /api/events` is a stream of Server-Sent Events (`text/event-stream`, not cached, the connection closed at its end). Each browser opens one; its `EventSource` reconnects by itself with the `Last-Event-ID` of the last batch it got. Where to start, `after`, is that header, or the `after` parameter, or 0.

The stream sends, in order:

1. `event: state`: the Workspace's state.
2. If the state's `seq` is below `after`, this is a new `netsim gui` process: the browser saw another one. `after` becomes 0, and a batch `[{"seq": 0, "type": "reset"}]` follows, so the browser drops what it holds.
3. If `0 < after < ` the last `reset`'s number, a Simulation started since the browser's last event: a batch with that `reset` event, its id that number.
4. The history since `after`, in batches of at most 5000 events, each batch's id the number of its last event.
5. Then the live events: once one arrives, the server waits 50 ms, then sends all that arrived as one batch (at most 20 batches a second), leaving out any event already sent in the history. Each batch's id is the number of its last event.

A batch is `event: batch`, its data a JSON list of events, each with its `seq`. When nothing has come for 15 s, a comment line (`: keepalive`) keeps the connection alive. The server subscribes before reading the history, so no event falls between the two. A browser more than 200,000 events behind is disconnected: it reconnects and catches up from the history.

### The front end's files

Any other GET or HEAD serves the built front end, embedded in the binary when it was built ([The GUI front end](gui-front-end.md), `rust/netsim/build.rs`):

- `/` serves `index.html`. A file that is not there gives 404, except `index.html` itself: when netsim was built without the front end, `/` serves a page saying how to build it (`cd gui && npm ci --ignore-scripts && npm run build`), and that the API is up.
- The type comes from the file's extension, with `; charset=utf-8` for text, JavaScript and SVG.
- Files under `assets/` (named by their content's hash) are cached for a year, as immutable; everything else is `no-store`.

## Constants

| Constant | Value |
|---|---|
| port | 7420 |
| Trace history | 100,000 entries |
| notes kept | 500 |
| console lines kept | 500 per ECU Application |
| batch delay | 50 ms |
| history batch | 5000 events |
| keepalive | 15 s |
| browser backlog | 200,000 events; in simulation time the Simulation waits at 2000 |
| patience with a browser, in simulation time | 5 s |
| clock events | every 200 ms |
| body limit | 1 MiB |
