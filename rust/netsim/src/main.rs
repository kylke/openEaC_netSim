// SPDX-License-Identifier: Apache-2.0
//! netsim: the Bus Side of the Bus Channels of emulated ECUs (adr/0004). Built
//! as `netsim-rs` until it replaces the Python netsim; it answers as `netsim`.
//!
//! Exit status: 0 when stopped, or when every ECU under test closed a Bus
//! Channel or exited; 1 when an ECU under test cannot be started or a Bus
//! Channel cannot be reached; 2 on a usage, manifest, Simulation file or
//! network error; 3 when an ECU speaks a Bus Channel protocol version this
//! tool does not know.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use netsim_core::network;
use netsim_core::show::{show_json, show_text};
use netsim_core::simulation::{SetupEcu, SimulationSetup};

const EXIT_USAGE: u8 = 2;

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

#[derive(Clone, Copy, ValueEnum)]
enum TraceFormat {
    Text,
    Jsonl,
}

#[derive(Args)]
struct RunningArgs {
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
    /// the ECU Manifest of an ECU under test (spec/ecu-manifest.md); repeat for several. Their network is used when --network is not given
    #[arg(long, required = true, value_name = "FILE")]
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
    /// a Simulation file to open
    #[arg(value_name = "SIMULATION")]
    file: Option<PathBuf>,
    /// an ECU Manifest to add; repeat for several
    #[arg(long, value_name = "FILE")]
    manifest: Vec<PathBuf>,
    /// the port on 127.0.0.1 (default 7420; 0: any free one)
    #[arg(long, default_value_t = 7420)]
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

fn show(network: NetworkArgs, format: ShowFormat) -> Result<(), String> {
    let path = network.network.ok_or("show needs --network")?;
    let network = network::load(&path, network.value.as_deref()).map_err(|e| e.to_string())?;
    let text = match format {
        ShowFormat::Text => show_text(&network),
        ShowFormat::Json => show_json(&network),
    };
    let mut out = std::io::stdout().lock();
    // A closed stdout (netsim-rs show | head) is not an error of netsim's.
    let _ = out.write_all(text.as_bytes()).and_then(|_| out.flush());
    Ok(())
}

const NOT_YET: &str = "is not in netsim-rs yet (PERF_REWRITE_PLAN.md): use netsim";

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

/// Reads and checks the Simulation; running it comes in step 4.
fn simulate(setup: Result<SimulationSetup, String>, command: &str) -> Result<(), String> {
    setup?.check().map_err(|e| e.to_string())?;
    Err(format!("running a Simulation ({command}) {NOT_YET}"))
}

fn from_manifests(ecus: &EcuArgs, rest_of_bus: bool) -> SimulationSetup {
    SimulationSetup {
        rest_of_bus,
        ..SimulationSetup::new(ecus.manifest.iter().map(|m| SetupEcu::new(m, ecus.attach)).collect())
    }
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
        Some(Command::RestOfBus(a)) => simulate(setup(a.network, Ok(from_manifests(&a.ecus, true))), "rest-of-bus"),
        Some(Command::Trace(a)) => simulate(setup(a.network, Ok(from_manifests(&a.ecus, false))), "trace"),
        Some(Command::Run(a)) => simulate(setup(a.network, SimulationSetup::load(&a.file).map_err(|e| e.to_string())), "run"),
        Some(Command::Gui(_)) => Err(format!("the GUI {NOT_YET}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(text) => {
            note(&text);
            ExitCode::from(EXIT_USAGE)
        }
    }
}
