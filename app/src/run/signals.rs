//! The run guard (decision D7): while a task runs, SIGHUP, SIGTERM or
//! SIGINT removes `run/<task>.state`, signals every descendant of this
//! process (the agent, the test commands, a grader's call), then kills the
//! process by that signal, so its status is 128+n. The descendants get the
//! same signal, except for SIGINT, where they get SIGTERM: a background job
//! of a non-interactive shell starts with SIGINT ignored and would survive.
//! SIGQUIT is not guarded: like a crash, it leaves the state file.
//!
//! The whole tree is signalled, not one group: GNU `timeout`, which wraps
//! the agent, moves itself into a group of its own. Bash's `ai-task` departs
//! here: a signal to its pid alone leaves the agent running.
//!
//! A group signal kills the agent's intermediate shells at delivery, before
//! the guard can walk the tree, and the kernel hands their children (the
//! `timeout` outside the group) to init. So while armed, on Linux this
//! process is a child subreaper (orphans come back to it, the walk stays
//! complete); on macOS, which has none, the guard keeps a snapshot of the
//! tree (pid and start time, every 50 ms) and also signals the snapshot's
//! survivors. A refresh keeps the previous snapshot's live processes (same
//! start time) besides the current tree, so a signal landing just before a
//! refresh cannot drop the orphans it made. A process forked less than one
//! poll before the signal, then orphaned by it, escapes on macOS. The
//! orphans a subreaper inherits stay zombies until this process exits, which
//! `ai --run` does when the run ends.
//!
//! The handler is `signal-hook`'s iterator on a thread of its own, installed
//! once per process and armed or disarmed by the [`RunGuard`], not
//! unregistered: `signal-hook` leaves an unregistered signal ignored, and a
//! later registration would not install the OS handler again. Dropping the
//! guard disarms it: a signal then kills the process as by default, nothing
//! removed, nothing signalled.
//!
//! The main thread can see the agent die before the guard thread has killed
//! the process (a group signal kills the agent at once). So a low-level
//! action sets `STOPPING` inside the signal handler, at delivery, and
//! [`checkpoint`], called by the run after each child wait, parks the caller
//! for good once it is set: the run never reaches its requeue or `DONE.md`.
//!
//! A signal ignored when the guard is first installed (SIGHUP under
//! `nohup`, SIGINT in a background job) is left ignored, as bash, which
//! cannot trap an inherited ignored signal in a non-interactive shell.
//!
//! Descendants in another session than this process's (a `setsid` proposal,
//! a tmux server) are left alone, with their own descendants: they are
//! meant to outlive the run.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use rustix::process::{Pid, Signal, kill_process};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use signal_hook::low_level::emulate_default_handler;

/// The state file of the run being guarded; `None` when disarmed.
static ARMED: Mutex<Option<PathBuf>> = Mutex::new(None);
static WATCHER: OnceLock<()> = OnceLock::new();
/// The signals the guard handles.
const GUARDED: [i32; 3] = [SIGHUP, SIGTERM, SIGINT];
/// Set in the signal handler itself, at delivery of a guarded signal.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// How many times the tree is listed again after a kill, for a child forked
/// between a listing and its parent's death.
const KILL_ROUNDS: usize = 3;

fn armed() -> MutexGuard<'static, Option<PathBuf>> {
    ARMED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Arms the guard on `state_file` until the returned value is dropped. One
/// run at a time: a second guard replaces the first.
#[must_use = "the guard disarms when dropped"]
pub struct RunGuard {
    state_file: PathBuf,
}

/// Arms the run guard on `state_file` (see the module doc).
pub fn install_run_guard(state_file: PathBuf) -> RunGuard {
    *armed() = Some(state_file.clone());
    #[cfg(target_os = "linux")]
    let _ = rustix::process::set_child_subreaper(Some(rustix::process::getpid()));
    WATCHER.get_or_init(|| {
        // A signal this process started with ignored (SIGHUP under `nohup`,
        // SIGINT in a background job) stays ignored, as bash cannot trap one.
        let handled: Vec<i32> = GUARDED.into_iter().filter(|&sig| !ignored(sig)).collect();
        for &sig in &handled {
            // SAFETY: an atomic store is async-signal-safe.
            unsafe {
                signal_hook::low_level::register(sig, || STOPPING.store(true, Ordering::SeqCst))
            }
            .expect("SIGHUP, SIGTERM and SIGINT can be handled");
        }
        let signals = Signals::new(&handled).expect("SIGHUP, SIGTERM and SIGINT can be handled");
        std::thread::Builder::new()
            .name("run-guard".into())
            .spawn(move || watch(signals))
            .expect("spawn the run guard thread");
    });
    RunGuard { state_file }
}

/// Whether `sig`'s disposition is SIG_IGN, read by `sigaction` with a null
/// new action.
fn ignored(sig: i32) -> bool {
    // SAFETY: zeroed is a valid `sigaction`; a null `act` only reads the
    // current disposition into `old`.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// Parks the calling thread for good when a guarded signal has been
/// delivered since the guard was first installed: the guard thread is about
/// to kill the process. Returns at once otherwise. A run calls it after each
/// child wait, so a child killed by the signal never reads as the child's
/// own exit.
pub fn checkpoint() {
    if STOPPING.load(Ordering::SeqCst) {
        loop {
            std::thread::park();
        }
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        let mut armed = armed();
        if armed.as_ref() == Some(&self.state_file) {
            *armed = None;
            #[cfg(target_os = "linux")]
            let _ = rustix::process::set_child_subreaper(None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn watch(mut signals: Signals) {
    for sig in signals.forever() {
        on_signal(sig, Vec::new);
    }
}

#[cfg(target_os = "macos")]
fn watch(mut signals: Signals) {
    const POLL: std::time::Duration = std::time::Duration::from_millis(50);
    let mut snapshot = macos::Snapshot::default();
    loop {
        for sig in signals.pending() {
            on_signal(sig, || snapshot.survivors());
        }
        if armed().is_some() {
            snapshot.refresh(std::process::id());
        } else {
            snapshot = macos::Snapshot::default();
        }
        std::thread::sleep(POLL);
    }
}

/// Steps 1–3 of D7 when armed; step 3 alone otherwise. `extra` lists the
/// processes to signal beyond the live tree (macOS's orphaned survivors).
fn on_signal(sig: i32, extra: impl Fn() -> Vec<u32>) {
    // Held until the process dies: a run ending on the main thread cannot
    // disarm the guard halfway.
    let armed = armed();
    if let Some(state) = armed.as_ref() {
        let _ = std::fs::remove_file(state);
        // SIGINT goes on as SIGTERM: a shell's background jobs ignore INT.
        let forward = if sig == SIGINT { SIGTERM } else { sig };
        if let Some(signal) = Signal::from_named_raw(forward) {
            kill_tree(signal, extra);
        }
    }
    let _ = emulate_default_handler(sig);
    // Not reached: the default action of every guarded signal ends the
    // process.
    std::process::exit(128 + sig);
}

/// Sends `signal` to every descendant of this process and to `extra`, then
/// lists again for the ones forked meanwhile, each pid signalled once.
fn kill_tree(signal: Signal, extra: impl Fn() -> Vec<u32>) {
    let mut signalled = HashSet::new();
    for _ in 0..KILL_ROUNDS {
        let mut pids = session_descendants(std::process::id());
        pids.extend(extra().into_iter().filter(|&p| in_my_session(p)));
        let fresh: Vec<u32> = pids.into_iter().filter(|&p| signalled.insert(p)).collect();
        if fresh.is_empty() {
            break;
        }
        for pid in fresh {
            if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
                let _ = kill_process(pid, signal);
            }
        }
    }
}

/// Every live descendant of `pid` (zombies excluded), children first, then
/// grandchildren, and so on. Empty when `pid` has none or is gone.
pub fn descendants(pid: u32) -> Vec<u32> {
    walk(pid, |_| true)
}

/// [`descendants`] in this process's session, the others pruned with their
/// own descendants.
fn session_descendants(pid: u32) -> Vec<u32> {
    walk(pid, in_my_session)
}

fn in_my_session(pid: u32) -> bool {
    let sid = |p: Option<Pid>| rustix::process::getsid(p).ok();
    let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
    pid.is_some_and(|p| sid(Some(p)).is_some_and(|s| Some(s) == sid(None)))
}

/// Breadth-first walk of `pid`'s live descendants, entering only the ones
/// `keep` accepts.
fn walk(pid: u32, keep: impl Fn(u32) -> bool) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    let children = {
        let table = linux::children_table();
        move |p: u32| table.get(&p).cloned().unwrap_or_default()
    };
    #[cfg(target_os = "macos")]
    let children = macos::children;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let children = |_: u32| Vec::<u32>::new();

    let mut seen = HashSet::from([pid]);
    let mut out = Vec::new();
    let mut next = 0;
    let mut parent = pid;
    loop {
        for child in children(parent) {
            if seen.insert(child) && keep(child) {
                out.push(child);
            }
        }
        let Some(&p) = out.get(next) else {
            return out;
        };
        parent = p;
        next += 1;
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;

    /// Parent pid to live children, from `/proc/<pid>/stat`.
    pub(super) fn children_table() -> HashMap<u32, Vec<u32>> {
        let mut table: HashMap<u32, Vec<u32>> = HashMap::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return table;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            // `pid (comm) state ppid …`; comm may hold spaces and parens.
            let Some((_, rest)) = stat.rsplit_once(") ") else {
                continue;
            };
            let mut fields = rest.split(' ');
            let state = fields.next().unwrap_or("");
            let Some(ppid) = fields.next().and_then(|f| f.parse::<u32>().ok()) else {
                continue;
            };
            if state != "Z" && state != "X" {
                table.entry(ppid).or_default().push(pid);
            }
        }
        table
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_int, c_void};
    use std::mem::size_of;

    use super::session_descendants;

    fn bsd_info(pid: u32) -> Option<libc::proc_bsdinfo> {
        let pid = c_int::try_from(pid).ok()?;
        // SAFETY: zeroed is a valid `proc_bsdinfo` (plain integers), and the
        // kernel writes at most `size` bytes into it.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = size_of::<libc::proc_bsdinfo>() as c_int;
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&raw mut info).cast::<c_void>(),
                size,
            )
        };
        (n == size).then_some(info)
    }

    fn live(info: &libc::proc_bsdinfo) -> bool {
        info.pbi_status != libc::SZOMB
    }

    /// `pid`'s live children, by `proc_listchildpids` (which returns a
    /// count of pids, not bytes).
    pub(super) fn children(pid: u32) -> Vec<u32> {
        let Ok(ppid) = libc::pid_t::try_from(pid) else {
            return Vec::new();
        };
        let mut cap = 64usize;
        loop {
            let mut buf: Vec<libc::pid_t> = vec![0; cap];
            let bytes = c_int::try_from(cap * size_of::<libc::pid_t>()).unwrap_or(c_int::MAX);
            // SAFETY: the buffer holds `bytes` bytes of `pid_t`s.
            let n = unsafe { libc::proc_listchildpids(ppid, buf.as_mut_ptr().cast(), bytes) };
            let Ok(n) = usize::try_from(n) else {
                return Vec::new();
            };
            if n < cap {
                buf.truncate(n);
                return buf
                    .into_iter()
                    .filter_map(|p| u32::try_from(p).ok())
                    .filter(|&p| p != 0 && bsd_info(p).is_some_and(|i| live(&i)))
                    .collect();
            }
            cap *= 4;
        }
    }

    fn started(pid: u32) -> Option<(u64, u64)> {
        bsd_info(pid)
            .filter(live)
            .map(|i| (i.pbi_start_tvsec, i.pbi_start_tvusec))
    }

    /// The tree as last seen: pid and start time, to tell a survivor from a
    /// reused pid.
    #[derive(Default)]
    pub(super) struct Snapshot(Vec<(u32, (u64, u64))>);

    impl Snapshot {
        /// The current tree, merged with the previous snapshot's processes
        /// still alive with the same start time. A signal that lands just
        /// before a refresh has already orphaned some of them out of the
        /// tree; the merge keeps them, so the next `survivors()` has them.
        pub(super) fn refresh(&mut self, root: u32) {
            let mut next: Vec<(u32, (u64, u64))> = self
                .0
                .iter()
                .copied()
                .filter(|&(p, start)| started(p) == Some(start))
                .collect();
            for p in session_descendants(root) {
                if let Some(start) = started(p)
                    && !next.contains(&(p, start))
                {
                    next.push((p, start));
                }
            }
            self.0 = next;
        }

        /// The snapshot's processes still alive (orphaned or not), and their
        /// descendants.
        pub(super) fn survivors(&self) -> Vec<u32> {
            let mut out = Vec::new();
            for &(pid, start) in &self.0 {
                if started(pid) == Some(start) {
                    out.push(pid);
                    out.extend(session_descendants(pid));
                }
            }
            out
        }
    }

    #[cfg(test)]
    mod tests {
        use std::os::unix::process::CommandExt;
        use std::process::Command;
        use std::time::{Duration, Instant};

        use super::{Snapshot, bsd_info, session_descendants};

        /// A group signal that lands between `pending()` and `refresh()`:
        /// the refresh walks a tree that has already lost the orphaned
        /// `timeout`, and must not forget it.
        #[test]
        fn refresh_after_the_signal_keeps_the_orphan() {
            if !Command::new("sh")
                .args(["-c", "command -v timeout >/dev/null"])
                .status()
                .unwrap()
                .success()
            {
                println!("note: no GNU timeout on PATH; nothing to orphan, skipped");
                return;
            }
            let me = std::process::id();
            let mut shell = Command::new("sh")
                .args(["-c", "timeout 30 sleep 31; exit $?"])
                .process_group(0)
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let timeout = loop {
                let tree = session_descendants(shell.id());
                if tree.len() == 2 {
                    break tree[0];
                }
                assert!(Instant::now() < deadline, "tree never complete: {tree:?}");
                std::thread::sleep(Duration::from_millis(20));
            };
            let mut snapshot = Snapshot::default();
            snapshot.refresh(me);

            // The group signal: the shell dies, `timeout` (own group) is
            // orphaned to launchd, out of this process's tree.
            let group = rustix::process::Pid::from_raw(shell.id() as i32).unwrap();
            rustix::process::kill_process_group(group, rustix::process::Signal::TERM).unwrap();
            let _ = shell.wait();
            while bsd_info(timeout).is_some_and(|i| i.pbi_ppid != 1) {
                assert!(Instant::now() < deadline, "timeout never orphaned");
                std::thread::sleep(Duration::from_millis(10));
            }
            snapshot.refresh(me);

            let survivors = snapshot.survivors();
            let kill = rustix::process::Pid::from_raw(timeout as i32).unwrap();
            let _ = rustix::process::kill_process(kill, rustix::process::Signal::TERM);
            assert!(
                survivors.contains(&timeout),
                "the orphaned timeout {timeout} was forgotten: {survivors:?}"
            );
        }
    }
}
