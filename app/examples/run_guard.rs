//! Test-only driver for `app/tests/run_signals.rs`: a stand-in for a run.
//!
//! `run_guard <state file> [--disarmed] [--line <sh line>] [--detached]
//! [--main-checkpoint <marker>]` installs the run guard on the state file
//! (and drops it at once with `--disarmed`), spawns
//! `sh -c 'sleep 30 & timeout 30 sleep 31'` (or the given line), prints
//! `ready`, and sleeps.
//!
//! `--detached` also spawns `sleep 30` in a session of its own, as a
//! proposal is launched, and prints `detached <pid>` before `ready`.
//! `--main-checkpoint` plays the run's main thread instead of sleeping:
//! it waits for the shell, calls `checkpoint()`, then writes the marker.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use ai_app::run::{checkpoint, install_run_guard};

fn main() {
    let mut args = std::env::args().skip(1);
    let state = PathBuf::from(args.next().expect("usage: run_guard <state file>"));
    let mut disarmed = false;
    let mut detached = false;
    let mut marker = None;
    let mut line = String::from("sleep 30 & timeout 30 sleep 31");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--disarmed" => disarmed = true,
            "--detached" => detached = true,
            "--line" => line = args.next().expect("--line needs a value"),
            "--main-checkpoint" => {
                marker = Some(PathBuf::from(
                    args.next().expect("--main-checkpoint needs a value"),
                ));
            }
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
    if detached {
        let mut command = Command::new("sleep");
        command.arg("30");
        // SAFETY: `setsid(2)` is async-signal-safe and touches no parent memory.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()
                    .map(drop)
                    .map_err(std::io::Error::from)
            });
        }
        // Never waited for: like a proposal, it is meant to outlive the run.
        #[expect(clippy::zombie_processes)]
        let child = command.spawn().expect("spawn the detached sleep");
        writeln!(out, "detached {}", child.id()).unwrap();
    }
    writeln!(out, "ready").unwrap();
    out.flush().unwrap();
    drop(out);

    if let Some(marker) = marker {
        let _ = agent.wait();
        checkpoint();
        std::fs::write(marker, "main thread went on\n").unwrap();
        return;
    }
    std::thread::sleep(Duration::from_secs(60));
    let _ = agent.kill();
    let _ = agent.wait();
}
