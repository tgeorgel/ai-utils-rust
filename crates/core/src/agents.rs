//! The read-only `ai-agent` views: `agents_dir` (lib.sh l.351–384) and all
//! of `reference/ai-utils/ai-agent` (`--list`, `--show`, `--validate`,
//! `--publish-plan`).
//!
//! Nothing here writes, anywhere: no agent call, no provider loaded, no
//! file moved or created, `publish_plan` included, which prints the `cp`
//! commands a human would run and runs none.
//!
//! Enumeration ports bash's `find` (`-P`, never following a symlink):
//! - `agent_dirs`: every directory directly under the root holding a
//!   regular `AGENT.md`; a symlinked root, agent directory or `AGENT.md`
//!   is not followed. A directory `find` cannot read makes it fail, which
//!   ends `--list` and `--validate` (bash `adirs=$(agent_dirs)` under
//!   `set -e`: status 1, no output); `--show` and `--publish-plan` read
//!   `"$(agent_dirs)"` in a here-string and carry on with what was found.
//! - `routine_files`: the regular files `*.md` directly in `routines/`
//!   (dotfiles and the bare `.md` included; a symlinked `routines/` lists
//!   nothing).
//!
//! Both are sorted in byte order (bash's `sort` in the C locale; a
//! production `LANG` may collate differently, the LANG/glob-order family).
//! Names are kept as bytes. Header values are read through
//! `taskfile::field` (lossy for non-UTF-8 content, the lossy family).
//!
//! Recorded departure: a slug starting with `-` reaches bash's
//! `grep -Fx "$slug"` as options (usage text on stderr; `--help` and
//! `--version` print text that reads as a duplicate); Rust compares the
//! slug as a string.

use crate::config::Config;
use crate::ctx::Ctx;
use crate::job::{
    Permission, agent_from_job_file, is_due, permission_from_job_file, read_last_run,
    runner_from_job_file,
};
use crate::picker::providers_dir;
use crate::run::io_text;
use crate::scheduled::{concat, first_token, is_space};
use crate::taskfile::field_file;
use chrono::{DateTime, FixedOffset};
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Where the definitions live, and how `--validate` names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentsView {
    pub root: PathBuf,
    /// `agents` for the default root, else the resolved root as printed.
    pub label: String,
}

/// `agents_dir`: `agents_root` from config, verbatim but for one trailing
/// `/`, with no existence fallback (a warning on `err`, and the path is
/// still returned); else `default_root`, which the caller chooses.
pub fn agents_dir(cfg: &Config, default_root: &Path, err: &mut dyn Write) -> AgentsView {
    match cfg.get("agents_root").filter(|v| !v.is_empty()) {
        Some(raw) => {
            let root = raw.strip_suffix('/').unwrap_or(raw);
            if !Path::new(root).is_dir() {
                let _ = writeln!(
                    err,
                    "agents_dir: agents_root is set but '{root}' is not a directory"
                );
            }
            AgentsView {
                root: PathBuf::from(root),
                label: root.to_owned(),
            }
        }
        None => AgentsView {
            root: default_root.to_path_buf(),
            label: "agents".to_owned(),
        },
    }
}

/// One agent: its directory name and its directory as `find` prints it.
struct Agent {
    name: Vec<u8>,
    dir: PathBuf,
}

impl Agent {
    fn charter(&self) -> PathBuf {
        concat(&self.dir, "AGENT.md")
    }
    fn routine(&self, file: &[u8]) -> PathBuf {
        let mut rel = b"routines/".to_vec();
        rel.extend_from_slice(file);
        concat(&self.dir, OsStr::from_bytes(&rel))
    }
}

fn bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

/// A real directory, not a symlink to one: what `find -P` descends into.
fn real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// `<dir>/<name>` as `find` builds it: one `/` dropped when `dir` already
/// ends in one.
fn find_join(dir: &Path, name: &[u8]) -> PathBuf {
    let d = bytes(dir);
    let mut p = d.strip_suffix(b"/").unwrap_or(d).to_vec();
    p.push(b'/');
    p.extend_from_slice(name);
    PathBuf::from(OsStr::from_bytes(&p))
}

/// `agent_dirs`, and whether `find` succeeded.
fn agent_dirs(root: &Path) -> (Vec<Agent>, bool) {
    if !root.is_dir() || !real_dir(root) {
        return (Vec::new(), true);
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return (Vec::new(), false);
    };
    let mut ok = true;
    let mut agents = Vec::new();
    for entry in rd {
        let Ok(entry) = entry else {
            ok = false;
            continue;
        };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(inner) = std::fs::read_dir(entry.path()) else {
            ok = false;
            continue;
        };
        let mut charter = false;
        for e in inner {
            match e {
                Ok(e) => {
                    charter |=
                        e.file_name() == "AGENT.md" && e.file_type().is_ok_and(|t| t.is_file());
                }
                Err(_) => ok = false,
            }
        }
        if charter {
            let name = entry.file_name().as_bytes().to_vec();
            let dir = find_join(root, &name);
            agents.push(Agent { name, dir });
        }
    }
    agents.sort_by(|a, b| a.name.cmp(&b.name));
    (agents, ok)
}

/// `routine_files`: the file names, sorted.
fn routine_files(agent: &Agent) -> Vec<Vec<u8>> {
    let dir = concat(&agent.dir, "routines");
    if !dir.is_dir() || !real_dir(&dir) {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<Vec<u8>> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().as_bytes().to_vec())
        .filter(|n| n.ends_with(b".md"))
        .collect();
    files.sort();
    files
}

fn slug_of(file: &[u8]) -> &[u8] {
    &file[..file.len() - 3]
}

/// `$SCHEDULED_DIR/<slug>.md`.
fn scheduled_job(ctx: &Ctx, slug: &[u8]) -> PathBuf {
    let mut name = slug.to_vec();
    name.extend_from_slice(b".md");
    concat(&ctx.tree.scheduled(), OsStr::from_bytes(&name))
}

/// `is_published`: a non-empty slug with a regular file in `scheduled/`.
fn is_published(ctx: &Ctx, slug: &[u8]) -> bool {
    !slug.is_empty() && scheduled_job(ctx, slug).is_file()
}

/// `tr -d '[:space:]' | tr '[:upper:]' '[:lower:]'`.
fn squeeze_lower(v: &str) -> String {
    strip_space(v).to_ascii_lowercase()
}

/// `tr -d '[:space:]'`.
fn strip_space(v: &str) -> String {
    v.chars()
        .filter(|&c| !(c.is_ascii() && is_space(c as u8)))
        .collect()
}

/// `permission_rank`: read < propose < act.
fn rank(level: &str) -> Option<u8> {
    match level {
        "read" => Some(0),
        "propose" => Some(1),
        "act" => Some(2),
        _ => None,
    }
}

fn perm_rank(p: Permission) -> u8 {
    match p {
        Permission::Read => 0,
        Permission::Propose => 1,
        Permission::Act => 2,
    }
}

/// `printf '%-Ns'` in the C locale: padded by bytes.
fn pad(line: &mut Vec<u8>, s: &[u8], width: usize) {
    line.extend_from_slice(s);
    line.resize(line.len() + width.saturating_sub(s.len()), b' ');
}

fn row(cols: [&[u8]; 6]) -> Vec<u8> {
    let mut line = Vec::new();
    for (s, w) in cols[..5].iter().zip([20, 26, 9, 12, 8]) {
        pad(&mut line, s, w);
        line.push(b' ');
    }
    line.extend_from_slice(cols[5]);
    line.push(b'\n');
    line
}

fn or_q(v: &str) -> &[u8] {
    if v.is_empty() { b"?" } else { v.as_bytes() }
}

/// `ai-agent --list`: one row per routine, grouped by agent. Status 1 only
/// when `find` fails (bash's `set -e`, no output).
pub fn list(ctx: &Ctx, view: &AgentsView, out: &mut dyn Write) -> u8 {
    let (agents, ok) = agent_dirs(&view.root);
    if !ok {
        return 1;
    }
    if agents.is_empty() {
        let _ = out.write_all(b"(no agents defined)\n");
        return 0;
    }
    let mut text = row([
        b"AGENT",
        b"ROUTINE",
        b"KIND",
        b"SCHEDULE",
        b"PERM",
        b"STATE",
    ]);
    let mut any = false;
    for agent in &agents {
        for file in routine_files(agent) {
            any = true;
            let slug = slug_of(&file);
            let path = agent.routine(&file);
            let kind = field_file(&path, "Kind");
            let sched = field_file(&path, "Schedule");
            // An unparseable permission shows as `?`, never as the default.
            let perm = permission_from_job_file(&path).map_or("?", Permission::as_str);
            let state: &[u8] = if is_published(ctx, slug) {
                b"published"
            } else {
                b"not published"
            };
            text.extend(row([
                &agent.name,
                slug,
                or_q(&kind),
                or_q(&sched),
                perm.as_bytes(),
                state,
            ]));
        }
    }
    if !any {
        text.extend_from_slice(b"(no routines defined)\n");
    }
    let _ = out.write_all(&text);
    0
}

/// `ai-agent --show <slug>`: the first routine of that slug in listing
/// order, under its charter's headers, then the file verbatim. Unknown:
/// a line on `err`, status 1. An unreadable routine stops after the
/// headers with status 1 (bash `cat` under `set -e`).
pub fn show(
    _ctx: &Ctx,
    view: &AgentsView,
    slug: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let (agents, _) = agent_dirs(&view.root);
    let found = agents.iter().find_map(|agent| {
        routine_files(agent)
            .into_iter()
            .find(|f| slug_of(f) == slug.as_bytes())
            .map(|f| (agent, agent.routine(&f)))
    });
    let Some((agent, path)) = found else {
        let _ = writeln!(err, "ai-agent: no routine with slug '{slug}'");
        return 1;
    };
    let charter = agent.charter();
    let mut text = b"# Agent: ".to_vec();
    text.extend_from_slice(&agent.name);
    for name in ["Domain", "Sources", "Permission-Ceiling"] {
        text.extend(format!("\n## {name}: {}", field_file(&charter, name)).bytes());
    }
    text.extend_from_slice(b"\n\n# Routine: ");
    text.extend_from_slice(slug.as_bytes());
    text.extend_from_slice(b" (");
    text.extend_from_slice(bytes(&path));
    text.extend_from_slice(b")\n\n");
    let _ = out.write_all(&text);
    match std::fs::read(&path) {
        Ok(body) => {
            let _ = out.write_all(&body);
            0
        }
        Err(e) => {
            let _ = writeln!(err, "ai-agent: {}: {}", path.display(), io_text(&e));
            1
        }
    }
}

/// `seen_slugs` (` <slug>` per routine so far) as bash tests it:
/// `tr ' ' '\n' | grep -Fx "$slug"` captured and tested non-empty. The
/// text is split on spaces, so a slug holding one makes its pieces
/// duplicates; the empty slug is never one (grep's match is an empty line).
fn already_seen(seen: &[u8], slug: &[u8]) -> bool {
    !slug.is_empty() && seen.split(|&b| b == b' ').any(|piece| piece == slug)
}

/// `ai-agent --validate`: one `OK:` or `ERROR:` line per charter and per
/// routine, errors joined by `; ` in bash's order; status 1 if any failed
/// (or if `find` failed, with no output). `now` only feeds `is_due`, of
/// which only an invalid schedule counts.
pub fn validate(
    ctx: &Ctx,
    view: &AgentsView,
    now: DateTime<FixedOffset>,
    out: &mut dyn Write,
) -> u8 {
    let (agents, ok) = agent_dirs(&view.root);
    if !ok {
        return 1;
    }
    if agents.is_empty() {
        let _ = out.write_all(b"(no agents defined)\n");
        return 0;
    }
    let label = view.label.as_bytes();
    let providers = providers_dir(ctx);
    let mut rc = 0;
    let mut seen: Vec<u8> = Vec::new();
    let mut text = Vec::new();
    let mut report = |text: &mut Vec<u8>, rel: &[u8], errs: &[Vec<u8>]| {
        let head: &[u8] = if errs.is_empty() { b"OK: " } else { b"ERROR: " };
        text.extend_from_slice(head);
        text.extend_from_slice(label);
        text.push(b'/');
        text.extend_from_slice(rel);
        if !errs.is_empty() {
            rc = 1;
            text.extend_from_slice(b": ");
            text.extend(errs.join(&b"; "[..]));
        }
        text.push(b'\n');
    };

    for agent in &agents {
        let charter = agent.charter();
        let mut errs: Vec<Vec<u8>> = Vec::new();
        let ceiling = squeeze_lower(&field_file(&charter, "Permission-Ceiling"));
        if field_file(&charter, "Domain").is_empty() {
            errs.push(b"## Domain is missing or empty".to_vec());
        }
        if field_file(&charter, "Sources").is_empty() {
            errs.push(b"## Sources is missing or empty".to_vec());
        }
        let ceil_rank = rank(&ceiling);
        if ceil_rank.is_none() {
            errs.push(
                format!(
                    "## Permission-Ceiling is '{}', expected read|propose|act",
                    or_unset(&ceiling)
                )
                .into_bytes(),
            );
        }
        let mut rel = agent.name.clone();
        rel.extend_from_slice(b"/AGENT.md");
        report(&mut text, &rel, &errs);

        let mut under = label.to_vec();
        under.push(b'/');
        under.extend_from_slice(&agent.name);
        under.push(b'/');

        for file in routine_files(agent) {
            let slug = slug_of(&file);
            let path = agent.routine(&file);
            let mut errs: Vec<Vec<u8>> = Vec::new();

            if slug.is_empty()
                || !slug
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
            {
                errs.push(b"file name must be <slug>.md with <slug> in [a-z0-9-]".to_vec());
            }

            let kind = squeeze_lower(&field_file(&path, "Kind"));
            if !matches!(kind.as_str(), "template" | "monitor" | "planner") {
                errs.push(
                    format!(
                        "## Kind is '{}', expected template|monitor|planner",
                        or_unset(&kind)
                    )
                    .into_bytes(),
                );
            }

            let sched = strip_space(&field_file(&path, "Schedule"));
            let slug_text = String::from_utf8_lossy(slug);
            if is_due(&sched, read_last_run(&ctx.tree, &slug_text), now).is_err() {
                errs.push(
                    format!(
                        "## Schedule is '{}', not a valid schedule",
                        or_unset(&sched)
                    )
                    .into_bytes(),
                );
            }

            match agent_from_job_file(&path) {
                None => errs.push(
                    b"## Agent is missing (required: it is what marks a job file as agent-layer)"
                        .to_vec(),
                ),
                Some(owner) if owner.as_bytes() != agent.name.as_slice() => {
                    let mut e =
                        format!("## Agent is '{owner}' but the routine lives under ").into_bytes();
                    e.extend_from_slice(&under);
                    errs.push(e);
                }
                Some(_) => {}
            }

            match permission_from_job_file(&path) {
                Err(_) => {
                    errs.push(b"## Permission does not parse, expected read|propose|act".to_vec())
                }
                Ok(p) => {
                    if ceil_rank.is_some_and(|c| perm_rank(p) > c) {
                        errs.push(
                            format!(
                                "## Permission '{}' exceeds the charter ceiling '{ceiling}'",
                                p.as_str()
                            )
                            .into_bytes(),
                        );
                    }
                }
            }

            let project = field_file(&path, "Project");
            let project = first_token(&project);
            if !project.is_empty() {
                let file = concat(&ctx.tree.projects(), format!("{project}.md"));
                if !file.is_file() {
                    let mut e = format!("## Project '{project}' has no ").into_bytes();
                    e.extend_from_slice(bytes(&file));
                    errs.push(e);
                }
            }

            // The raw header, not the default runner: only a value written
            // in the file can be wrong.
            if let Some(runner) = runner_from_job_file(&path, None)
                && !concat(&providers, format!("{runner}.sh")).is_file()
            {
                errs.push(
                    format!("## Runner '{runner}' has no providers/{runner}.sh").into_bytes(),
                );
            }

            if already_seen(&seen, slug) {
                let mut e = b"slug '".to_vec();
                e.extend_from_slice(slug);
                e.extend_from_slice(b"' is already used by another routine");
                errs.push(e);
            } else {
                seen.push(b' ');
                seen.extend_from_slice(slug);
            }

            let job = scheduled_job(ctx, slug);
            if job.is_file() && agent_from_job_file(&job).is_none() {
                let mut e = b"slug '".to_vec();
                e.extend_from_slice(slug);
                e.extend_from_slice(b"' collides with the non-agent job ");
                e.extend_from_slice(bytes(&job));
                errs.push(e);
            }

            let mut rel = agent.name.clone();
            rel.extend_from_slice(b"/routines/");
            rel.extend_from_slice(&file);
            report(&mut text, &rel, &errs);
        }
    }
    let _ = out.write_all(&text);
    rc
}

fn or_unset(v: &str) -> &str {
    if v.is_empty() { "<unset>" } else { v }
}

/// `ai-agent --publish-plan [slug]`: PRINTS the `cp` a human would run for
/// each routine (or the one named), and runs nothing. An empty slug means
/// every routine, as bash's `[ -z "$want" ]` does.
pub fn publish_plan(ctx: &Ctx, view: &AgentsView, slug: Option<&str>, out: &mut dyn Write) -> u8 {
    let want = slug.filter(|s| !s.is_empty());
    let scheduled = ctx.tree.scheduled();
    let mut text =
        b"# Publish plan. Nothing below has been executed.\n# Copying a routine into ".to_vec();
    text.extend_from_slice(bytes(&scheduled));
    text.extend_from_slice(
        b" makes it LIVE on the next sweep\n\
          # of a scheduler that is already in cron, so publishing is a deliberate\n\
          # human step. Review the routine, then run the command yourself.\n\n",
    );
    let (agents, _) = agent_dirs(&view.root);
    let mut any = false;
    for agent in &agents {
        for file in routine_files(agent) {
            let slug = slug_of(&file);
            if want.is_some_and(|w| w.as_bytes() != slug) {
                continue;
            }
            any = true;
            text.extend_from_slice(b"# ");
            text.extend_from_slice(&agent.name);
            text.push(b'/');
            text.extend_from_slice(slug);
            if is_published(ctx, slug) {
                text.extend_from_slice(b" is already published; this would overwrite it.");
            }
            text.extend_from_slice(b"\ncp '");
            text.extend_from_slice(bytes(&agent.routine(&file)));
            text.extend_from_slice(b"' '");
            text.extend_from_slice(bytes(&scheduled_job(ctx, slug)));
            text.extend_from_slice(b"'\n\n");
        }
    }
    if !any {
        match want {
            Some(w) => text.extend(format!("# (no routine with slug '{w}')\n").bytes()),
            None => text.extend_from_slice(b"# (no routines to publish)\n"),
        }
    }
    let _ = out.write_all(&text);
    0
}
