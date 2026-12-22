//! NetFusion — manage several internet connections at once.
//!
//! The GUI runs as a normal user. Everything that needs privileges goes through the PolicyKit helper.

mod monitoring;
mod notify;
mod routing_svc;
mod runtime;
mod shared;
mod speed_svc;
mod wifi_svc;

use netfusion_core::AppConfig;
use netfusion_ui::UiLink;
use std::process::ExitCode;
use std::sync::mpsc::channel;

const HELP: &str = "NetFusion — multi-connection network manager

USAGE:
    netfusion [--demo]

OPTIONS:
    --demo       Run with SIMULATED networks, traffic and applications (nothing real is read or changed)
    --version    Print the version
    -h, --help   Print this help
";

fn main() -> ExitCode {
    let mut demo = false;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--demo" => demo = true,
            "--version" | "-V" => {
                println!("netfusion {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option '{other}'\n\n{HELP}");
                return ExitCode::from(2);
            }
        }
    }
    // The GUI must never run as root: a bug in it would then own the machine.
    if running_as_root() {
        eprintln!("NetFusion refuses to run as root. Start it as a normal user; it asks for permission only when needed.");
        return ExitCode::from(1);
    }

    let mut notes = Vec::new();
    let config = match AppConfig::load() {
        Ok(c) => c,
        Err(e) => {
            notes.push(format!("could not read the configuration, using defaults: {e}"));
            AppConfig::default()
        }
    };

    let (cmd_tx, cmd_rx) = channel();
    let (ev_tx, ev_rx) = channel();
    let services = runtime::spawn(config.clone(), demo, notes, cmd_rx, ev_tx);

    let result = netfusion_ui::run(config, UiLink { cmd: cmd_tx, events: ev_rx }, demo);
    // the UI sends Shutdown from on_exit; wait briefly so usage is flushed to disk
    let _ = services.join();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("the window could not be shown: {e}\nIs a display (Wayland/X11) available?");
            ExitCode::from(1)
        }
    }
}

fn running_as_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    // /proc/self is owned by the effective uid of the process — avoids an `unsafe` libc call.
    std::fs::metadata("/proc/self").map(|m| m.uid() == 0).unwrap_or(false)
}
