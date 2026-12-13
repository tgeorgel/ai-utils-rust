//! Test-only driver for `app/tests/run_signals.rs`: a stand-in for a run.
//!
//! `run_guard <state file> [--disarmed] [--line <sh line>]` installs the run
//! guard on the state file (and drops it at once with `--disarmed`), spawns
//! `sh -c 'sleep 30 & timeout 30 sleep 31'` (or the given line), prints
//! `ready`, and sleeps.

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use ai_app::run::install_run_guard;

fn main() {
    let mut args = std::env::args().skip(1);
    let state = PathBuf::from(args.next().expect("usage: run_guard <state file>"));
    let mut disarmed = false;
    let mut line = String::from("sleep 30 & timeout 30 sleep 31");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--disarmed" => disarmed = true,
            "--line" => line = args.next().expect("--line needs a value"),
            other => panic!("run_guard: unknown argument {other}"),
        }
    }

    let guard = install_run_guard(state);
    if disarmed {
        drop(guard);
    }
    let mut agent = Command::new("sh")
        .arg("-c")
        .arg(&line)
        .spawn()
        .expect("spawn sh");
    let mut out = std::io::stdout().lock();
    writeln!(out, "ready").unwrap();
    out.flush().unwrap();
    drop(out);
    std::thread::sleep(Duration::from_secs(60));
    let _ = agent.kill();
    let _ = agent.wait();
}
