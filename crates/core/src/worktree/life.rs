//! The worktree lifecycle of `lib.sh` (l.1017-1300): `worktree_ensure`,
//! `worktree_setup` and `worktree_teardown` with their hook runner,
//! `worktree_container_path`, `worktree_commit`, `worktree_claim` and
//! `worktree_remove`.
//!
//! Where bash sends a command's output to stderr (`>&2`), it goes to `err`
//! here, stdout and stderr through one file so their order is kept.

use super::{
    WORKTREE_DIRNAME, concat, git, trim_nl, worktree_dirty, worktree_gitdir, worktree_owner,
    worktree_registered, worktree_slug,
};
use std::ffi::OsStr;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

/// `worktree_ensure`'s failure: `code` 1 (not a repository, or no usable
/// slug) or 3 (git refused), and `message`, the last line it wrote to `err`
/// (bash's `tail -n 1` of it), which the run's refusal reason uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureError {
    pub code: u8,
    pub message: String,
}

/// `worktree_claim`'s refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    /// Bash's exit 1: another task owns the dirty worktree (its slug on
    /// stdout). Also an `ai-owner` that cannot be written, with no owner.
    Held(String),
    /// Bash's exit 2: no git dir.
    NoGitDir,
}

fn bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

/// The exit status as bash reports it: `128 + signal` when killed.
fn code(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// Runs `cmd` with stdout and stderr both into one anonymous file, as
/// bash's `cmd >&2` with the caller's stderr: the exit status and the
/// output, in the order written. 127 when it cannot be started.
fn merged(cmd: &mut Command) -> (i32, Vec<u8>) {
    let started = (|| {
        let mut f = tempfile::tempfile()?;
        let status = cmd
            .stdin(Stdio::null())
            .stdout(f.try_clone()?)
            .stderr(f.try_clone()?)
            .status()?;
        let mut out = Vec::new();
        f.seek(SeekFrom::Start(0))?;
        f.read_to_end(&mut out)?;
        Ok::<_, std::io::Error>((code(status), out))
    })();
    started.unwrap_or_else(|e| (127, format!("{e}\n").into_bytes()))
}

fn git_cmd(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args);
    c
}

/// `$(git -C <dir> <args> 2>/dev/null)` with `env` added: stdout on
/// success.
fn git_env(dir: &Path, args: &[&str], env: &[(String, String)]) -> Option<String> {
    let out = git_cmd(dir, args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git -C <dir> <args> >&2`: both streams to `err`; true on success.
fn git_to(dir: &Path, args: &[&str], err: &mut dyn Write) -> bool {
    let (rc, out) = merged(&mut git_cmd(dir, args));
    let _ = err.write_all(&out);
    rc == 0
}

/// `$(git -C <dir> <args>)` with stderr to `err`: stdout on success.
fn git_capture(dir: &Path, args: &[&str], err: &mut dyn Write) -> Option<String> {
    let out = git_cmd(dir, args).stdin(Stdio::null()).output().ok()?;
    let _ = err.write_all(&out.stderr);
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git -C <top> worktree prune >&2 2>/dev/null || true`: git's stdout to
/// `err`, its stderr dropped.
pub(super) fn git_worktree_prune(top: &Path, err: &mut dyn Write) {
    if let Ok(out) = git_cmd(top, &["worktree", "prune"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        let _ = err.write_all(&out.stdout);
    }
}

/// `${x%/}`: one trailing `/` dropped.
pub(super) fn strip_slash(p: &Path) -> &Path {
    Path::new(OsStr::from_bytes(
        bytes(p).strip_suffix(b"/").unwrap_or(bytes(p)),
    ))
}

/// `basename <p>`: the last component, trailing slashes ignored.
fn basename(p: &Path) -> &[u8] {
    let b = bytes(p);
    let end = b.len() - b.iter().rev().take_while(|&&c| c == b'/').count();
    if end == 0 {
        return if b.is_empty() { b"" } else { b"/" };
    }
    let start = b[..end]
        .iter()
        .rposition(|&c| c == b'/')
        .map_or(0, |i| i + 1);
    &b[start..end]
}

/// `$(tail -n 1 <file>)` over what was written.
fn last_line(buf: &[u8]) -> String {
    let body = buf.strip_suffix(b"\n").unwrap_or(buf);
    let line = body.rsplit(|&c| c == b'\n').next().unwrap_or(b"");
    String::from_utf8_lossy(line)
        .trim_end_matches('\n')
        .to_owned()
}

/// `worktree_ensure` (l.1043): creates, or reuses, the worktree of task
/// `name` at `<top>/.ai-worktrees/<slug>` on branch `ai/<slug>` (an
/// existing branch is checked out, a new one starts at `base`, `HEAD` when
/// empty), with `--relative-paths`. Returns the directory in it matching
/// `workdir`: the worktree root, or the same subdirectory. Adds
/// `/.ai-worktrees/` to `info/exclude` once, and prunes registrations
/// whose directory is gone first. A path at the target that git does not
/// know is refused (code 3) and left alone. Git's own output goes to `err`.
pub fn worktree_ensure(
    workdir: &Path,
    name: &str,
    base: &str,
    err: &mut dyn Write,
) -> Result<PathBuf, EnsureError> {
    let mut buf = Vec::new();
    let r = ensure_into(workdir, name, base, &mut buf);
    let _ = err.write_all(&buf);
    r.map_err(|code| EnsureError {
        code,
        message: last_line(&buf),
    })
}

fn ensure_into(workdir: &Path, name: &str, base: &str, buf: &mut Vec<u8>) -> Result<PathBuf, u8> {
    let Some(slug) = worktree_slug(name) else {
        let _ = writeln!(buf, "no usable worktree slug for '{name}'");
        return Err(1);
    };
    let Some(top) = git(workdir, &["rev-parse", "--show-toplevel"]) else {
        buf.extend_from_slice(bytes(workdir));
        buf.extend_from_slice(b" is not inside a git repository\n");
        return Err(1);
    };
    let top = PathBuf::from(trim_nl(&top));
    let prefix = git_capture(workdir, &["rev-parse", "--show-prefix"], buf).unwrap_or_default();
    let prefix = trim_nl(&prefix);
    let wt = concat(&concat(&top, WORKTREE_DIRNAME), &slug);
    let branch = format!("ai/{slug}");

    let common = git_capture(
        &top,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        buf,
    )
    .ok_or(3u8)?;
    let info = concat(Path::new(trim_nl(&common)), "info");
    let _ = std::fs::create_dir_all(&info);
    let excl = info.join("exclude");
    let entry = format!("/{WORKTREE_DIRNAME}/");
    let listed =
        std::fs::read(&excl).is_ok_and(|b| b.split(|&c| c == b'\n').any(|l| l == entry.as_bytes()));
    if !listed {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&excl)
            .and_then(|mut f| writeln!(f, "{entry}"));
    }

    // A worktree whose directory was deleted by hand still blocks the add.
    git_worktree_prune(&top, buf);

    let wt_s = wt.to_string_lossy();
    if worktree_registered(&top, &wt) {
    } else if wt.exists() {
        buf.extend_from_slice(b"refusing: ");
        buf.extend_from_slice(bytes(&wt));
        buf.extend_from_slice(b" exists but is not a registered worktree\n");
        return Err(3);
    } else if git(
        &top,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_some()
    {
        if !git_to(
            &top,
            &["worktree", "add", "--relative-paths", &wt_s, &branch],
            buf,
        ) {
            return Err(3);
        }
    } else {
        let start = if base.is_empty() { "HEAD" } else { base };
        let args = [
            "worktree",
            "add",
            "--relative-paths",
            "-b",
            &branch,
            &wt_s,
            start,
        ];
        if !git_to(&top, &args, buf) {
            return Err(3);
        }
    }
    Ok(match prefix.strip_suffix('/').unwrap_or(prefix) {
        "" => wt,
        sub => concat(&wt, sub),
    })
}

/// `worktree_claim` (l.1189): records `slug` as the owner of `wt`
/// (`<gitdir>/ai-owner`), unless ANOTHER task owns it while it is dirty
/// (`Held(owner)`). The owner's own retry, and a stale owner over a clean
/// tree, are allowed.
pub fn worktree_claim(wt: &Path, slug: &str) -> Result<(), ClaimError> {
    let gitdir = worktree_gitdir(wt).ok_or(ClaimError::NoGitDir)?;
    let owner = worktree_owner(wt);
    if !owner.is_empty() && owner != slug && worktree_dirty(wt).is_some() {
        return Err(ClaimError::Held(owner));
    }
    std::fs::write(gitdir.join("ai-owner"), format!("{slug}\n"))
        .map_err(|_| ClaimError::Held(String::new()))
}

/// `[[:space:]]` in the C locale.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// `worktree_hook_script` (l.1108): the body of a `## Worktree Setup` or
/// `## Worktree Teardown` section with its code-fence lines (```` ``` ````
/// or `~~~` after leading whitespace) dropped and trailing newlines
/// stripped; `None` when only whitespace is left.
pub fn worktree_hook_script(section: &str) -> Option<String> {
    let input = format!("{section}\n");
    let kept: Vec<&str> = input
        .split_terminator('\n')
        .filter(|l| {
            let t = l.trim_start_matches(is_space);
            !(t.starts_with("```") || t.starts_with("~~~"))
        })
        .collect();
    let script = kept.join("\n");
    let script = script.trim_end_matches('\n');
    (!script.chars().all(is_space)).then(|| script.to_owned())
}

/// `worktree_run_hook` (l.1121): `timeout <limit> bash -e -c <script>` from
/// inside `dir`, with `env` (what the caller has exported), then
/// `AI_MAIN_WORKDIR`, `AI_WORKTREE` and, when `cwt` is set,
/// `AI_CONTAINER_WORKTREE` over it; its output to `err`. The script's
/// status (124 on timeout).
fn run_hook(
    dir: &Path,
    main: &Path,
    script: &str,
    limit: u64,
    cwt: &str,
    env: &[(String, String)],
    err: &mut dyn Write,
) -> i32 {
    if !dir.is_dir() {
        // bash: `cd "$dir" || exit 1`.
        return 1;
    }
    let mut c = Command::new("timeout");
    c.envs(env.iter().map(|(k, v)| (k, v)));
    c.arg(limit.to_string())
        .args(["bash", "-e", "-c", script])
        .current_dir(dir)
        // What `cd "$dir"` leaves in $PWD: the path as written.
        .env("PWD", strip_slashes(dir))
        .env("AI_MAIN_WORKDIR", main)
        .env("AI_WORKTREE", dir);
    if !cwt.is_empty() {
        c.env("AI_CONTAINER_WORKTREE", cwt);
    }
    let (rc, out) = merged(&mut c);
    let _ = err.write_all(&out);
    rc
}

fn strip_slashes(p: &Path) -> &Path {
    let b = bytes(p);
    let end = b.len() - b.iter().rev().take_while(|&&c| c == b'/').count();
    Path::new(OsStr::from_bytes(if end == 0 {
        &b[..b.len().min(1)]
    } else {
        &b[..end]
    }))
}

/// `git ls-files --others --exclude-standard --directory --full-name :/ |
/// sort`: the untracked paths, byte order.
fn untracked(wt: &Path) -> Vec<Vec<u8>> {
    let out = git_cmd(
        wt,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--directory",
            "--full-name",
            ":/",
        ],
    )
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .output()
    .map(|o| o.stdout)
    .unwrap_or_default();
    let mut v: Vec<Vec<u8>> = out
        .strip_suffix(b"\n")
        .unwrap_or(&out)
        .split(|&c| c == b'\n')
        .map(<[u8]>::to_vec)
        .collect();
    v.sort();
    v
}

/// `worktree_setup` (l.1082): runs the project's `## Worktree Setup` once
/// per worktree from inside it (the `ai-setup-done` marker in its git dir),
/// recording in `ai-setup-paths` what it left untracked. False (bash's 2)
/// when the git dir cannot be found or the script fails; a failure leaves
/// no marker and is reported on `err`.
pub fn worktree_setup(
    wt: &Path,
    main: &Path,
    script: &str,
    limit_sec: u64,
    err: &mut dyn Write,
) -> bool {
    let Some(gitdir) = worktree_gitdir(wt) else {
        return false;
    };
    if gitdir.join("ai-setup-done").is_file() {
        return true;
    }
    if let Some(script) = worktree_hook_script(script) {
        let before = untracked(wt);
        let rc = run_hook(wt, main, &script, limit_sec, "", &[], err);
        if rc != 0 {
            let _ = err.write_all(format!("worktree setup failed (exit {rc}) in ").as_bytes());
            let _ = err.write_all(bytes(wt));
            let _ = err.write_all(b"\n");
            return false;
        }
        let after = untracked(wt);
        // comm -13: lines only in `after`, both sorted.
        let (mut i, mut paths) = (0, Vec::new());
        for line in &after {
            while i < before.len() && before[i] < *line {
                i += 1;
            }
            if i < before.len() && before[i] == *line {
                i += 1;
                continue;
            }
            let p = line.strip_suffix(b"/").unwrap_or(line);
            if !p.is_empty() {
                paths.extend_from_slice(p);
                paths.push(b'\n');
            }
        }
        let _ = std::fs::write(gitdir.join("ai-setup-paths"), paths);
    }
    let _ = std::fs::write(gitdir.join("ai-setup-done"), "");
    true
}

/// `worktree_teardown` (l.1144): runs the project's `## Worktree Teardown`
/// from inside `dir` with a 300 s limit (bash's
/// `WORKTREE_TEARDOWN_TIMEOUT_SEC` override is not read), with
/// `AI_CONTAINER_WORKTREE` = `<container>/.ai-worktrees/<basename dir>`
/// when `container` is set. `env` is what the caller has exported (the
/// run's `AI_*` variables at landing, nothing from the sweep). A failure is
/// a warning on `err`, never a veto.
pub fn worktree_teardown(
    dir: &Path,
    main: &Path,
    script: &str,
    container: &str,
    label: &str,
    env: &[(String, String)],
    err: &mut dyn Write,
) {
    let container = container.strip_suffix('/').unwrap_or(container);
    let Some(script) = worktree_hook_script(script) else {
        return;
    };
    let cwt = if container.is_empty() {
        String::new()
    } else {
        format!(
            "{container}/{WORKTREE_DIRNAME}/{}",
            String::from_utf8_lossy(basename(dir))
        )
    };
    let rc = run_hook(dir, main, &script, 300, &cwt, env, err);
    if rc != 0 {
        let of = if label.is_empty() {
            String::new()
        } else {
            format!(" of project '{label}'")
        };
        let _ = err.write_all(
            format!("warning: ## Worktree Teardown{of} failed (exit {rc}) in ").as_bytes(),
        );
        let _ = err.write_all(bytes(dir));
        let _ = err.write_all(b"; removing it anyway\n");
    }
}

/// `worktree_container_path` (l.1162): `container` (one trailing `/`
/// dropped) when `workdir` is the repository top, else `""`.
pub fn worktree_container_path(workdir: &Path, container: &str) -> String {
    if container.is_empty() {
        return String::new();
    }
    match git(workdir, &["rev-parse", "--show-prefix"]) {
        Some(prefix) if trim_nl(&prefix).is_empty() => {
            container.strip_suffix('/').unwrap_or(container).to_owned()
        }
        _ => String::new(),
    }
}

/// `worktree_commit` (l.1173): commits everything in `wt` but the setup
/// artefacts, with the message in file `msg`, hooks not bypassed. Nothing
/// to commit is success. Clears the owner on success. Git's output is
/// dropped, as `ai-task` drops it. Every git child, and so its hooks, gets
/// `env`: what the caller has exported.
pub fn worktree_commit(wt: &Path, msg: &Path, env: &[(String, String)]) -> bool {
    let Some(gitdir) = worktree_gitdir(wt) else {
        return false;
    };
    let git = |dir: &Path, args: &[&str]| git_env(dir, args, env);
    if git(wt, &["add", "-A", ":/"]).is_none() {
        return false;
    }
    let list = std::fs::read(gitdir.join("ai-setup-paths")).unwrap_or_default();
    // `while read`: a last line without its newline is not read.
    for p in list.split_inclusive(|&c| c == b'\n') {
        let Some(p) = p.strip_suffix(b"\n") else {
            break;
        };
        if !p.is_empty() {
            let spec = format!(":(top){}", String::from_utf8_lossy(p));
            let _ = git(wt, &["reset", "-q", "--", &spec]);
        }
    }
    if git(wt, &["diff", "--cached", "--quiet"]).is_none() {
        let msg = msg.to_string_lossy();
        if git(wt, &["commit", "-q", "-F", &msg]).is_none() {
            return false;
        }
    }
    match std::fs::remove_file(gitdir.join("ai-owner")) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// `worktree_remove` (l.1250): removes task `name`'s worktree, keeping its
/// branch. True when it is gone or was never registered. Refused (false)
/// while it holds uncommitted work; otherwise the teardown runs first (with
/// `env`, what the caller has exported), and a removal git refuses is
/// reported on `err` with git's message.
pub fn worktree_remove(
    workdir: &Path,
    name: &str,
    teardown: &str,
    container: &str,
    proj: &str,
    env: &[(String, String)],
    err: &mut dyn Write,
) -> bool {
    let Some(slug) = worktree_slug(name) else {
        return false;
    };
    let Some(top) = git(workdir, &["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    let top = PathBuf::from(trim_nl(&top));
    let wt = concat(&concat(&top, WORKTREE_DIRNAME), &slug);
    if !worktree_registered(&top, &wt) {
        return true;
    }
    if worktree_dirty(&wt).is_some() {
        let _ = err.write_all(b"keeping ");
        let _ = err.write_all(bytes(&wt));
        let _ = err.write_all(b": it holds uncommitted changes\n");
        return false;
    }
    worktree_teardown(
        &wt,
        strip_slash(workdir),
        teardown,
        &worktree_container_path(workdir, container),
        proj,
        env,
        err,
    );
    let wt_s = wt.to_string_lossy();
    let out = git_cmd(&top, &["worktree", "remove", "--force", &wt_s])
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output();
    let (rc, msg) = match out {
        Ok(o) => (code(o.status), o.stderr),
        Err(e) => (127, e.to_string().into_bytes()),
    };
    if rc == 0 {
        return true;
    }
    let mut msg = msg.as_slice();
    while let Some(m) = msg.strip_suffix(b"\n") {
        msg = m;
    }
    let _ = err.write_all(b"could not remove worktree ");
    let _ = err.write_all(bytes(&wt));
    let _ = err.write_all(format!(" (git exit {rc}): ").as_bytes());
    let _ = err.write_all(if msg.is_empty() { b"no message" } else { msg });
    let _ = err.write_all(b"\n");
    false
}
