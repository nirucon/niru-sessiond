//! NIRU-SESSIOND: one process for the NIRUX session helpers.
//!
//! The helpers that used to run as separate programs (the session daemon
//! `niructl session`, the idle ladder NIRUIDLE, the clipboard history and the
//! touchpad gesture bridge) run here as tasks, one thread each, with the same
//! code: every helper repository builds its daemon as a library as well as a
//! program (see `niruwm/embed`).
//!
//! The supervisor is a single event loop on the main thread. It sleeps in
//! `poll` on the control socket, a pipe the task threads write to when they
//! end, and the X connection (to notice the end of the session); it only has
//! a timeout while a task waits for its restart. Nothing is polled.
//!
//! A task that panics or fails is caught on its own thread and started again
//! after a backoff (1 s doubling to 60 s); after five failures within ten
//! minutes it is left stopped and `niru-sessiond status` says so. The other
//! tasks are not affected. A task that ends with status 0 (for example the
//! session daemon when one already runs for the display) is not restarted.

mod control;
mod supervisor;
mod tasks;

use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "Usage: niru-sessiond [run] [--only TASKS] [--without TASKS] [--no-sleep-lock] [--session-parts PARTS]
       niru-sessiond status [--json]
       niru-sessiond restart TASK
       niru-sessiond tasks
       niru-sessiond --version

TASKS is a comma-separated list of: session, idle, clipboard, gestures.
PARTS (the session task, as `niructl session --only`): nightlight, power,
display, place, sleep-lock, frugal.";

/// `$XDG_RUNTIME_DIR/niru-sessiond`, or a private folder under /tmp.
pub fn runtime_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| {
            // SAFETY: getuid cannot fail.
            PathBuf::from(format!("/tmp/niru-sessiond-{}", unsafe { libc::getuid() }))
        });
    base.join("niru-sessiond")
}

/// The display this host belongs to, as a file name part (":0" -> "0").
pub fn display_key() -> String {
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let key: String = display
        .trim_start_matches(':')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let key = if key.is_empty() { "none".into() } else { key };
    // Tests run several hosts, one task each, on one display.
    match std::env::var("NIRU_SESSIOND_NAME") {
        Ok(name) if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric()) => {
            format!("{key}-{name}")
        }
        _ => key,
    }
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join(format!("{}.sock", display_key()))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None | Some("run" | "--only" | "--without" | "--no-sleep-lock" | "--session-parts") => {
            let rest = if args.first().map(String::as_str) == Some("run") {
                &args[1..]
            } else {
                &args[..]
            };
            match tasks::Selection::parse(rest) {
                Ok(selection) => supervisor::run(selection),
                Err(e) => {
                    eprintln!("niru-sessiond: {e}\n{USAGE}");
                    2
                }
            }
        }
        Some("status") => control::status(args.iter().any(|a| a == "--json")),
        Some("restart") if args.len() == 2 => control::restart(&args[1]),
        Some("tasks") => {
            for t in tasks::ALL {
                println!("{}\t{}", t.name, t.about);
            }
            0
        }
        Some("--version" | "version") => {
            println!("NIRU-SESSIOND {VERSION}");
            0
        }
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            0
        }
        Some(_) => {
            eprintln!("{USAGE}");
            2
        }
    };
    std::process::exit(code);
}
