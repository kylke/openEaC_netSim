// SPDX-License-Identifier: Apache-2.0
//! netsim: the Bus Side of the Bus Channels of emulated ECUs (adr/0004).
//!
//! Exit status: 0 when stopped (or at the end of --duration), or when every ECU under test closed a Bus
//! Channel or exited; 1 when an ECU under test cannot be started, or a Bus
//! Channel or an outside connection cannot be reached; 2 on a usage, manifest, Simulation file or
//! network error; 3 when an ECU speaks a Bus Channel protocol version this
//! tool does not know.

mod gui;
mod signals;

use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand, ValueEnum};
use netsim_core::connection::{ConnectionKind, SetupConnection, SharedBus};
use netsim_core::network;
use netsim_core::show::{show_json, show_text};
use netsim_core::simulation::{EcuState, Event, Failure, Pace, SetupEcu, SimulationSetup, SimulationTime};
use netsim_silkit::SilKit;

/// Events kept for the output: about 2 s of four full 1 Mbit/s buses.
const OUTPUT_BUFFER: usize = 65_536;
/// How often the output is printed: the longest a Trace line waits.
const OUTPUT_TICK: Duration = Duration::from_millis(1);
const EXIT_OK: u8 = 0;
const EXIT_CHANNEL: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_PROTOCOL: u8 = 3;

#[derive(Parser)]
#[command(name = "netsim", about = "The Bus Side of the CAN Bus Channels of emulated ECUs.")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Args)]
struct NetworkArgs {
    /// the OEM's Network Description (or a Network Extension of it), a .star file
    #[arg(long, value_name = "FILE")]
    network: Option<PathBuf>,
    /// the network value the file defines (default: its only one)
    #[arg(long, value_name = "NAME")]
    value: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
enum ShowFormat {
    Text,
    Json,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TraceFormat {
    Text,
    Jsonl,
}

#[derive(Args)]
struct LibraryArgs {
    /// SIL Kit's libSilKit.so, for Simulations that share a bus through SIL Kit (default: the system's)
    #[arg(long, value_name = "FILE")]
    silkit_library: Option<PathBuf>,
}

impl LibraryArgs {
    /// The kinds of outside connections netsim has (adr/0006).
    fn kinds(&self) -> Vec<Arc<dyn ConnectionKind>> {
        // absolute: a name without a folder would be looked up in the system's
        let library = self.silkit_library.as_deref().map(netsim_core::paths::abspath);
        vec![Arc::new(SilKit::new(library.as_deref()))]
    }
}

/// An outside connection through SIL Kit (spec/simulation-file.md).
#[derive(Args)]
struct SilKitArgs {
    /// share this bus through SIL Kit, as NAME when it is called otherwise there; repeat for several
    #[arg(long, value_name = "BUS[=NAME]", value_parser = shared_bus)]
    silkit_bus: Vec<SharedBus>,
    /// an ECU that an outside tool plays: the Rest of Bus leaves it out; repeat for several
    #[arg(long, value_name = "ECU", requires = "silkit_bus")]
    silkit_ecu: Vec<String>,
    /// SIL Kit's registry (default silkit://localhost:8500)
    #[arg(long, value_name = "URI", requires = "silkit_bus")]
    silkit_registry: Option<String>,
    /// the name netsim joins SIL Kit under (default netsim)
    #[arg(long, value_name = "NAME", requires = "silkit_bus")]
    silkit_name: Option<String>,
}

/// BUS or BUS=NAME.
fn shared_bus(text: &str) -> Result<SharedBus, String> {
    let (bus, name) = match text.split_once('=') {
        Some((bus, name)) => (bus, Some(name)),
        None => (text, None),
    };
    if bus.is_empty() || name == Some("") {
        return Err("give BUS, or BUS=NAME".into());
    }
    Ok(SharedBus {
        bus: bus.to_string(),
        name: name.map(str::to_string),
    })
}

impl SilKitArgs {
    fn connections(&self) -> Vec<SetupConnection> {
        if self.silkit_bus.is_empty() {
            return Vec::new();
        }
        let settings = [("registry", &self.silkit_registry), ("name", &self.silkit_name)];
        vec![SetupConnection {
            kind: netsim_silkit::KIND.to_string(),
            buses: self.silkit_bus.clone(),
            ecus: self.silkit_ecu.clone(),
            settings: settings
                .into_iter()
                .filter_map(|(key, value)| Some((key.to_string(), value.clone()?.into())))
                .collect(),
        }]
    }
}

/// Running in simulation time, unless told otherwise (adr/0007).
#[derive(Args)]
struct TimeArgs {
    /// run in host time instead of simulation time: every ECU under test on a clock of its own, through its Bus Channels. For ECU Manifests without a `step`
    #[arg(long)]
    host_time: bool,
    /// the size of a Step, in milliseconds (default 1)
    #[arg(long, value_name = "MS", conflicts_with = "host_time", value_parser = |text: &str| micros(text, 1e3))]
    step_size: Option<Duration>,
    /// at most as fast as real time
    #[arg(long, conflicts_with = "host_time")]
    real_time: bool,
    /// stop after this much simulation time, in seconds
    #[arg(long, value_name = "S", conflicts_with = "host_time", value_parser = |text: &str| micros(text, 1e6))]
    duration: Option<Duration>,
}

/// A number of units, each `unit` microseconds: a whole number of microseconds, at least 1.
fn micros(text: &str, unit: f64) -> Result<Duration, String> {
    let us = text.parse::<f64>().map_err(|e| e.to_string())? * unit;
    let whole = us.round();
    if !(1.0..=1e15).contains(&whole) || (us - whole).abs() > 1e-3 {
        return Err("give a whole number of microseconds, at least 1".into());
    }
    Ok(Duration::from_micros(whole as u64))
}

impl TimeArgs {
    fn simulation_time(&self) -> Option<SimulationTime> {
        let default = SimulationTime::default();
        (!self.host_time).then_some(SimulationTime {
            step: self.step_size.unwrap_or(default.step),
            pace: if self.real_time { Pace::RealTime } else { Pace::Fastest },
            duration: self.duration,
            held: false,
        })
    }
}

#[derive(Args)]
struct RunningArgs {
    #[command(flatten)]
    time: TimeArgs,
    #[command(flatten)]
    library: LibraryArgs,
    /// how long to wait for each socket (default 30 s)
    #[arg(long, value_name = "S", default_value_t = 30.0)]
    connect_timeout: f64,
    /// Trace format (default text)
    #[arg(long, value_enum, default_value = "text")]
    format: TraceFormat,
    /// do not print the Trace
    #[arg(long)]
    quiet: bool,
}

#[derive(Args)]
struct EcuArgs {
    /// the ECU Manifest of an ECU under test (spec/ecu-manifest.md); repeat for several. Their network is used when --network is not given. Needed unless a bus is shared (--silkit-bus)
    #[arg(long, required_unless_present = "silkit_bus", value_name = "FILE")]
    manifest: Vec<PathBuf>,
    /// connect to the ECUs already running instead of starting them with their manifests' commands
    #[arg(long)]
    attach: bool,
    /// also save this Simulation as a Simulation file, for netsim run
    #[arg(long, value_name = "FILE")]
    save: Option<PathBuf>,
}

#[derive(Args)]
struct SimulateArgs {
    #[command(flatten)]
    network: NetworkArgs,
    #[command(flatten)]
    ecus: EcuArgs,
    #[command(flatten)]
    silkit: SilKitArgs,
    #[command(flatten)]
    running: RunningArgs,
}

#[derive(Args)]
struct RunArgs {
    #[command(flatten)]
    network: NetworkArgs,
    #[command(flatten)]
    running: RunningArgs,
    /// a Simulation file (*.sim.json)
    #[arg(value_name = "SIMULATION")]
    file: PathBuf,
}

#[derive(Args)]
struct GuiArgs {
    #[command(flatten)]
    network: NetworkArgs,
    #[command(flatten)]
    library: LibraryArgs,
    /// a Simulation file to open
    #[arg(value_name = "SIMULATION")]
    file: Option<PathBuf>,
    /// an ECU Manifest to add; repeat for several
    #[arg(long, value_name = "FILE")]
    manifest: Vec<PathBuf>,
    /// the port on 127.0.0.1 (default 7420; 0: any free one)
    #[arg(long, default_value_t = gui::server::DEFAULT_PORT)]
    port: u16,
    /// only print the URL
    #[arg(long)]
    no_browser: bool,
    /// how long to wait for each socket (default 30 s)
    #[arg(long, value_name = "S", default_value_t = 30.0)]
    connect_timeout: f64,
}

#[derive(Subcommand)]
enum Command {
    /// print a network: ECUs, buses, Frames and Signals
    Show {
        #[command(flatten)]
        network: NetworkArgs,
        #[arg(long, value_enum, default_value = "text")]
        format: ShowFormat,
    },
    /// run the ECUs under test, play every other ECU of the network around them, and print the Trace, until stopped
    RestOfBus(SimulateArgs),
    /// run the ECUs under test and print each Frame they send, decoded, with its ECU time
    Trace(SimulateArgs),
    /// run a saved Simulation (spec/simulation-file.md)
    Run(RunArgs),
    /// serve the GUI on 127.0.0.1 and open it in the browser (adr/0003)
    Gui(GuiArgs),
}

fn note(text: &str) {
    eprintln!("netsim: {text}");
}

fn show(network: NetworkArgs, format: ShowFormat) -> Result<u8, String> {
    let path = network.network.ok_or("show needs --network")?;
    let network = network::load(&path, network.value.as_deref()).map_err(|e| e.to_string())?;
    let text = match format {
        ShowFormat::Text => show_text(&network),
        ShowFormat::Json => show_json(&network),
    };
    let mut out = std::io::stdout().lock();
    // A closed stdout (netsim show | head) is not an error of netsim's.
    let _ = out.write_all(text.as_bytes()).and_then(|_| out.flush());
    Ok(EXIT_OK)
}

/// The Simulation a command runs, from a Simulation file or ECU Manifests,
/// with --network in place of the one it names.
fn setup(network: NetworkArgs, from: Result<SimulationSetup, String>) -> Result<SimulationSetup, String> {
    let setup = from?;
    match (network.network, network.value) {
        (Some(file), value) => Ok(setup.with_network(file, value.as_deref())),
        (None, Some(_)) => Err("--value names a value of --network".into()),
        (None, None) => Ok(setup),
    }
}

/// Prints the events of a Simulation: the Trace on stdout, notes and
/// console lines on stderr. Returns once the Simulation unsubscribed it.
fn print_events(events: std::sync::mpsc::Receiver<Arc<Event>>, format: TraceFormat, quiet: bool) {
    let mut out = BufWriter::with_capacity(64 * 1024, std::io::stdout());
    let mut line = String::with_capacity(512);
    let mut print = |event: &Event, out: &mut BufWriter<std::io::Stdout>| match event {
        Event::Trace(entry) if !quiet => {
            line.clear();
            if format == TraceFormat::Jsonl {
                entry.write_json(&mut line);
            } else {
                line.push_str(&entry.text());
            }
            line.push('\n');
            let _ = out.write_all(line.as_bytes());
        }
        Event::Note { text, .. } => {
            let _ = out.flush();
            note(text);
        }
        Event::Console { application, line } => {
            let _ = out.flush();
            eprintln!("{application}| {line}");
        }
        Event::Lagged(missed) => {
            let _ = out.flush();
            note(&format!("the output could not keep up: {missed} events were not printed"));
        }
        _ => {}
    };
    // Waits for an event, prints it and all that wait behind it, flushes once,
    // then lets a tick's worth gather: under load, neither the writes nor the
    // wake-ups go per Frame, and a line waits at most a tick.
    while let Ok(event) = events.recv() {
        print(&event, &mut out);
        while let Ok(event) = events.try_recv() {
            print(&event, &mut out);
        }
        let _ = out.flush();
        std::thread::sleep(OUTPUT_TICK);
    }
    let _ = out.flush();
}

/// Runs the Simulation until stopped (Ctrl-C, SIGTERM), or until none of its
/// ECUs under test, if it has some, runs any more. The exit status says how its ECUs ended.
fn simulate(setup: Result<SimulationSetup, String>, running: &RunningArgs, save: Option<&PathBuf>) -> Result<u8, String> {
    let setup = setup?;
    let timeout = Duration::try_from_secs_f64(running.connect_timeout).map_err(|_| "--connect-timeout must be a number of seconds")?;
    let simulation = match running.time.simulation_time() {
        Some(time) => setup.create_with(timeout, time, &running.library.kinds()),
        None => setup.create_in_host_time(timeout, &running.library.kinds()),
    };
    let simulation = Arc::new(simulation.map_err(|e| e.to_string())?);
    if let Some(path) = save {
        // once it is known to make a Simulation
        setup
            .save(path)
            .map_err(|e| format!("{}: {}", path.display(), netsim_core::paths::strerror(&e)))?;
        note(&format!("saved the Simulation in {}", path.display()));
    }
    let network = simulation.network();
    note(&format!("network {}: {}", network.name, network.contributors.join(", ")));
    // A slow reader of the output must not slow the bus (docs/user/cli.md,
    // Output): past this many events waiting, the Trace loses entries and a
    // note says so. In simulation time, the Simulation waits instead.
    let subscription = simulation.subscribe(OUTPUT_BUFFER);
    let (format, quiet) = (running.format, running.quiet);
    let printer = std::thread::spawn(move || print_events(subscription.events, format, quiet));
    signals::catch();
    let aborter = {
        let simulation = simulation.clone();
        std::thread::spawn(move || {
            while Arc::strong_count(&simulation) > 1 {
                if signals::stop_requested() {
                    simulation.abort();
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    };
    // It fails when an outside connection cannot be opened: a note says why.
    let started = simulation.start().is_ok();
    let since = Instant::now();
    while !signals::stop_requested() && !simulation.wait(Duration::from_millis(50)) {}
    let took = since.elapsed().as_secs_f64();
    simulation.stop();
    simulation.unsubscribe(subscription.id);
    let ran = simulation.simulation_time().map(|t| t.as_secs_f64());
    let ecus = simulation.ecus();
    let broke = simulation.clock_broke();
    drop(simulation); // the aborter sees it is the last one
    let _ = aborter.join();
    let _ = printer.join();
    if let Some(ran) = ran.filter(|_| started) {
        note(&format!(
            "ran {ran:.3} s of simulation time in {took:.1} s ({:.1} times real time)",
            ran / took
        ));
    }
    let failed = |f: Failure| ecus.iter().any(|e| e.state == EcuState::Failed && e.failure == Some(f));
    Ok(if failed(Failure::Protocol) {
        EXIT_PROTOCOL
    } else if !started || broke || failed(Failure::Start) {
        EXIT_CHANNEL
    } else {
        EXIT_OK
    })
}

/// Serves the GUI on the Simulation file, the manifests and the network given.
fn run_gui(a: GuiArgs) -> Result<u8, String> {
    let from = match &a.file {
        Some(file) => SimulationSetup::load(file).map_err(|e| e.to_string()),
        None => Ok(SimulationSetup::new(Vec::new())),
    };
    let mut setup = setup(a.network, from)?;
    // the manifests come after the file's ECUs
    setup.ecus.extend(a.manifest.iter().map(|m| SetupEcu::new(m, false)));
    let timeout = Duration::try_from_secs_f64(a.connect_timeout).map_err(|_| "--connect-timeout must be a number of seconds")?;
    let workspace = gui::workspace::Workspace::new(setup, a.file.as_deref(), timeout, a.library.kinds());
    signals::catch(); // SIGTERM stops like Ctrl-C: the Simulation is stopped on the way out
    gui::server::serve(workspace, a.port, !a.no_browser, signals::stop_requested)?;
    Ok(EXIT_OK)
}

fn from_options(a: &SimulateArgs, rest_of_bus: bool) -> SimulationSetup {
    let ecus = a.ecus.manifest.iter().map(|m| SetupEcu::new(m, a.ecus.attach));
    SimulationSetup {
        rest_of_bus,
        connections: a.silkit.connections(),
        ..SimulationSetup::new(ecus.collect())
    }
}

/// `rest-of-bus`, and `trace` without the Rest of Bus.
fn simulate_options(a: SimulateArgs, rest_of_bus: bool) -> Result<u8, String> {
    let from = from_options(&a, rest_of_bus);
    simulate(setup(a.network, Ok(from)), &a.running, a.ecus.save.as_ref())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        None => {
            // As Python's argparse says it.
            eprintln!("usage: netsim [-h] COMMAND ...");
            eprintln!("netsim: error: the following arguments are required: COMMAND");
            return ExitCode::from(EXIT_USAGE);
        }
        Some(Command::Show { network, format }) => show(network, format),
        Some(Command::RestOfBus(a)) => simulate_options(a, true),
        Some(Command::Trace(a)) => simulate_options(a, false),
        Some(Command::Run(a)) => simulate(
            setup(a.network, SimulationSetup::load(&a.file).map_err(|e| e.to_string())),
            &a.running,
            None,
        ),
        Some(Command::Gui(a)) => run_gui(a),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(text) => {
            note(&text);
            ExitCode::from(EXIT_USAGE)
        }
    }
}
