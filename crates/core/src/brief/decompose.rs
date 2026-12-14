//! The decomposition run: `ai-brief --run FILE` (l.354–879).
//!
//! One agent call turns the brief into task blocks; a draft the validator
//! rejects gets one repair call within the same time budget. The blocks are
//! extracted into `backlog-for-review/` only, stamped with the stamp
//! runner, checked as a dependency graph and linted; then the brief is
//! archived. Every failure puts the brief back in `briefs/` and leaves a
//! `run/<ts>_<brief>.raw` file. The auth cooldown touched or cleared is the
//! decomposing runner's.

use super::criteria::brief_criteria_issues;
use super::extract::extract_task_files;
use super::graph::repair_brief_task_graph;
use super::lint::{has_warnings_section, lint_task_criteria};
use super::prompt::{decomposition_prompt, repair_prompt, work_prompt};
use super::stamp::{resolve_invocation_runner, resolve_stamp_runner, stamp_runner_section};
use super::text::{is_space, records};
use crate::ctx::Ctx;
use crate::notify::Notifier;
use crate::picker::providers_dir;
use crate::providers::limit::{
    UsageLimit, call_limit, effective_reset, local_minute, pause_runner,
};
use crate::providers::{Provider, RunRequest, load_provider};
use crate::queue::{task_name, task_stem};
use crate::run::{io_text, mv, realpath_m};
use crate::taskfile::model_from_task;
use chrono::{DateTime, FixedOffset, NaiveDateTime};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

/// One `ai-brief --run FILE [--runner NAME]`.
#[derive(Debug, Clone, Copy)]
pub struct DecomposeArgs<'a> {
    /// The brief, as given (the launcher moved it into `run/`).
    pub brief_file: &'a Path,
    /// The brief as typed, for `Brief file not found`; `None`: `brief_file`.
    pub brief_display: Option<&'a OsStr>,
    /// `--runner NAME`; empty means absent.
    pub runner_flag: Option<&'a str>,
}

/// What the run talks to besides the tree.
pub struct BriefDeps<'a> {
    pub notifier: &'a dyn Notifier,
    /// The wall clock (for `date +%s`) and local time (for the formatted
    /// dates); read at every bash `date` call.
    pub now: &'a dyn Fn() -> (SystemTime, NaiveDateTime),
    /// The local time of an epoch: a usage limit's reset time.
    pub local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecomposeOutcome {
    /// The batch is in `backlog-for-review/`, the brief archived. `warned`
    /// tasks carry a `## Criteria Warnings` section; `stripped`: a dangling
    /// `## Depends-on` was removed.
    Published {
        tasks: usize,
        warned: usize,
        stripped: bool,
    },
    /// The call reported an auth failure: brief restored, cooldown set.
    AuthDeferred,
    /// The call reported a usage limit: brief restored, the runner paused
    /// until `reset` (the effective one), or for the cooldown.
    UsageLimitDeferred {
        reset: Option<SystemTime>,
    },
    Failed(BriefFailure),
    NotFound,
    NoRunner,
    NoStampRunner,
    StampProviderMissing,
    ProviderLoad(String),
    /// A `set -e` stop; `status` is the failing command's exit status.
    Aborted {
        message: String,
        status: u8,
    },
}

/// Why nothing was published (the brief restored, a `.raw` file left).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BriefFailure {
    /// Non-zero status and no text (124: timeout).
    Interrupted {
        status: i32,
    },
    Empty,
    /// The draft failed validation and the repair did not pass.
    CriteriaRejected,
    NoTaskFiles,
    InvalidGraph,
    StampMissing,
}

/// The process exit status of a run.
pub fn exit_code(o: &DecomposeOutcome) -> u8 {
    match o {
        DecomposeOutcome::Published { .. }
        | DecomposeOutcome::AuthDeferred
        | DecomposeOutcome::UsageLimitDeferred { .. } => 0,
        DecomposeOutcome::Aborted { status, .. } => *status,
        _ => 1,
    }
}

type Step<T> = Result<T, DecomposeOutcome>;

/// `ai-brief: <message>` on `err`: bash's `set -e` stops here.
fn abort(err: &mut dyn Write, message: String, status: u8) -> DecomposeOutcome {
    let _ = writeln!(err, "ai-brief: {message}");
    DecomposeOutcome::Aborted { message, status }
}

fn abort_io(err: &mut dyn Write, path: &Path, e: &io::Error) -> DecomposeOutcome {
    abort(err, format!("{}: {}", path.display(), io_text(e)), 1)
}

/// `mktemp`.
fn temp_file(err: &mut dyn Write) -> Step<NamedTempFile> {
    NamedTempFile::new().map_err(|e| abort(err, format!("mktemp: {}", io_text(&e)), 1))
}

/// `rm -f`: a missing file is fine.
fn rm_f(path: &Path, err: &mut dyn Write) -> Step<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(abort_io(err, path, &e)),
        _ => Ok(()),
    }
}

/// `$(...)`: trailing newlines removed.
fn strip(s: &str) -> &str {
    s.trim_end_matches('\n')
}

/// `$(printf '%s' "$(ai_json_text …)" | tr -d '\r')`.
fn result_text(p: &dyn Provider, json: &Path) -> String {
    strip(&p.json_text(json).replace('\r', "")).to_owned()
}

/// `brief_criteria_issues` on `printf '%s\n' "$text"`, as `$(...)` holds it
/// (lossy: Ruling 1).
fn criteria_issues(text: &str) -> String {
    let mut draft = text.as_bytes().to_vec();
    draft.push(b'\n');
    let issues = brief_criteria_issues(&draft);
    strip(&String::from_utf8_lossy(&issues)).to_owned()
}

/// `printf '%s\n' "$text" | grep '^===TASK_FILE_BEGIN: ' | sort`.
fn task_names(text: &str) -> Vec<&str> {
    let mut names: Vec<&str> = text
        .split('\n')
        .filter(|l| l.starts_with("===TASK_FILE_BEGIN: "))
        .collect();
    names.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names
}

/// `grep -qE '^## Runner([[:space:]]|$)' FILE`.
fn has_runner_line(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| {
        records(&b)
            .into_iter()
            .any(|l| match l.strip_prefix(b"## Runner") {
                Some([]) => true,
                Some([c, ..]) => is_space(*c),
                None => false,
            })
    })
}

/// `PREFIX<stem>SUFFIX` as a file name: the stem's raw bytes kept, so a
/// name that is not UTF-8 is not renamed (bash builds these paths from
/// `basename "$BRIEF_FILE" .md`, bytes as they are).
fn stem_file(prefix: &str, stem: &OsStr, suffix: &str) -> OsString {
    let mut n = OsString::from(prefix);
    n.push(stem);
    n.push(suffix);
    n
}

fn epoch_secs(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

/// Decomposes one brief.
pub fn decompose(
    ctx: &Ctx,
    args: &DecomposeArgs,
    deps: &BriefDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> DecomposeOutcome {
    let brief_file = args.brief_file;
    // The raw stem names files; the lossy name is only printed or written.
    let brief_stem = task_stem(brief_file);
    let brief_name = task_name(brief_file);
    let timestamp = (deps.now)().1.format("%Y-%m-%d_%H-%M").to_string();
    let today = (deps.now)().1.format("%Y-%m-%d").to_string();
    let tree = &ctx.tree;
    let raw_file = tree
        .run()
        .join(stem_file(&format!("{timestamp}_"), &brief_stem, ".raw"));
    let archive = tree.briefs_done().join(stem_file("", &brief_stem, ".md"));

    if !brief_file.is_file() {
        let shown = args.brief_display.unwrap_or(brief_file.as_os_str());
        let mut m = b"Brief file not found: ".to_vec();
        m.extend_from_slice(shown.as_bytes());
        m.push(b'\n');
        let _ = err.write_all(&m);
        return DecomposeOutcome::NotFound;
    }
    let Some(decomp) = resolve_invocation_runner(ctx, args.runner_flag) else {
        // bash names `$SCRIPT_DIR/config`: the providers directory's parent,
        // as `load_provider`'s own message names it.
        let dir = providers_dir(ctx);
        let base = dir.parent().unwrap_or(Path::new(""));
        let _ = writeln!(
            err,
            "No runner: pass --runner NAME or set default_runner in {}/config",
            base.display()
        );
        return DecomposeOutcome::NoRunner;
    };
    let Some(stamp) = resolve_stamp_runner(ctx, brief_file, args.runner_flag) else {
        let _ = writeln!(
            err,
            "No runner to stamp: brief has no ## Runner and config sets no default_runner."
        );
        return DecomposeOutcome::NoStampRunner;
    };
    let dir = providers_dir(ctx);
    // Checked before the agent call: a stamp naming no provider would make
    // a batch no run can ever claim.
    if let Err(e) = load_provider(&stamp, Some(&dir), &ctx.cfg, ctx.cli_path.as_deref()) {
        let _ = writeln!(err, "{e}");
        let _ = writeln!(
            err,
            "Refusing to decompose: ## Runner '{stamp}' has no provider."
        );
        return DecomposeOutcome::StampProviderMissing;
    }
    let provider = match load_provider(&decomp, Some(&dir), &ctx.cfg, ctx.cli_path.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            return DecomposeOutcome::ProviderLoad(e.to_string());
        }
    };

    // The review queue is the only task destination created here.
    let mut failed = None;
    for d in [
        tree.run(),
        tree.briefs(),
        tree.briefs_done(),
        tree.backlog_review(),
    ] {
        if let Err(e) = std::fs::create_dir_all(&d) {
            failed.get_or_insert((d, e));
        }
    }
    if let Some((d, e)) = failed {
        return abort_io(err, &d, &e);
    }

    let mut r = Decompose {
        ctx,
        deps,
        brief_file,
        brief_stem,
        brief_name,
        decomp,
        stamp,
        raw_file,
        archive,
        today,
        provider,
        err_tmp: None,
    };
    match r.go(out, err) {
        Ok(o) | Err(o) => o,
    }
}

/// The run once both runners are known and loaded.
struct Decompose<'a> {
    ctx: &'a Ctx,
    deps: &'a BriefDeps<'a>,
    brief_file: &'a Path,
    /// `BRIEF_NAME` as bytes: every path built from it.
    brief_stem: OsString,
    /// `BRIEF_NAME` as text (lossy): messages and the `.raw` header.
    brief_name: String,
    decomp: String,
    stamp: String,
    raw_file: PathBuf,
    archive: PathBuf,
    today: String,
    provider: Box<dyn Provider>,
    /// `ERR_TMP`: `write_raw` appends it while it exists.
    err_tmp: Option<NamedTempFile>,
}

impl Decompose<'_> {
    fn notify_failed(&self, body: &str) {
        self.deps
            .notifier
            .critical(&format!("ai-brief [{}]: Brief Failed", self.decomp), body);
    }

    /// `write_raw TEXT`: the header, the text, and the stderr capture while
    /// `ERR_TMP` exists and is not empty.
    fn write_raw(&self, text: &str, err: &mut dyn Write) -> Step<()> {
        let date = (self.deps.now)().1.format("%Y-%m-%d %H:%M");
        let mut body = format!(
            "# ai-brief debug capture: {}\n# {date} (decomposed by: {}, tasks stamped: {})\n\n",
            self.brief_name, self.decomp, self.stamp
        )
        .into_bytes();
        if !text.is_empty() {
            body.extend_from_slice(text.as_bytes());
            body.push(b'\n');
        }
        if let Some(e) = &self.err_tmp {
            let captured = std::fs::read(e.path()).unwrap_or_default();
            if !captured.is_empty() {
                body.extend_from_slice(b"\n_stderr:_\n```\n");
                body.extend(captured);
                body.extend_from_slice(b"```\n");
            }
        }
        std::fs::write(&self.raw_file, body).map_err(|e| abort_io(err, &self.raw_file, &e))
    }

    /// `{ … } >> "$RAW_FILE"`.
    fn append_raw(&self, bytes: &[u8], err: &mut dyn Write) -> Step<()> {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.raw_file)
            .and_then(|mut f| f.write_all(bytes))
            .map_err(|e| abort_io(err, &self.raw_file, &e))
    }

    /// Pauses the decomposing runner through its cooldown marker: an auth
    /// failure (`None`), or a usage limit, both at `now`.
    fn pause(&self, limit: Option<&UsageLimit>, now: SystemTime, err: &mut dyn Write) -> Step<()> {
        let Some(marker) = self.ctx.tree.cooldown_path(&self.decomp) else {
            return Ok(());
        };
        let cooldown = Duration::from_secs(self.ctx.cfg.auth_cooldown_min().saturating_mul(60));
        pause_runner(&marker, limit, now, cooldown).map_err(|e| abort_io(err, &marker, &e))
    }

    /// `restore_brief`: back to `briefs/<name>.md`, a no-op when the brief
    /// is gone or already there.
    fn restore_brief(&self, err: &mut dyn Write) -> Step<()> {
        let briefs = self.ctx.tree.briefs();
        std::fs::create_dir_all(&briefs).map_err(|e| abort_io(err, &briefs, &e))?;
        let dest = briefs.join(stem_file("", &self.brief_stem, ".md"));
        if !self.brief_file.exists() {
            return Ok(());
        }
        if std::fs::canonicalize(self.brief_file).is_ok_and(|p| p == realpath_m(&dest)) {
            return Ok(());
        }
        mv(self.brief_file, &dest).map_err(|e| abort_io(err, self.brief_file, &e))
    }

    /// `rm -f` of every manifest file in `backlog-for-review/`.
    fn rollback(&self, manifest: &[String], err: &mut dyn Write) -> Step<()> {
        let dir = self.ctx.tree.backlog_review();
        for name in manifest.iter().filter(|n| !n.is_empty()) {
            rm_f(&dir.join(name), err)?;
        }
        Ok(())
    }

    fn go(&mut self, out: &mut dyn Write, err: &mut dyn Write) -> Step<DecomposeOutcome> {
        let ctx = self.ctx;
        let brief_text = std::fs::read(self.brief_file).map_err(|e| {
            // `PROJECT=$(project_from_task …)`: awk cannot open the brief.
            abort(
                err,
                format!("{}: {}", self.brief_file.display(), io_text(&e)),
                2,
            )
        })?;
        let prompt = decomposition_prompt(
            ctx,
            self.brief_file,
            &brief_text,
            &self.today,
            &self.stamp,
            err,
        );
        let mut model_raw = model_from_task(&String::from_utf8_lossy(&brief_text));
        if model_raw.is_empty() {
            model_raw = ctx.cfg.default_model().unwrap_or_default();
        }
        let model = self.provider.model_alias(&model_raw);
        let timeout_min = ctx.cfg.brief_timeout_min();

        let _ = writeln!(
            out,
            "Decomposing '{}' with runner '{}' (timeout {timeout_min}m).",
            self.brief_name, self.decomp
        );
        let _ = writeln!(
            out,
            "Emitted tasks will be stamped: ## Runner {}",
            self.stamp
        );

        let json_tmp = temp_file(err)?;
        self.err_tmp = Some(temp_file(err)?);
        let json = json_tmp.path().to_path_buf();
        let errf = self
            .err_tmp
            .as_ref()
            .map(|t| t.path().to_path_buf())
            .unwrap();

        let budget = timeout_min.saturating_mul(60);
        let deadline = epoch_secs((self.deps.now)().0) + budget as i64;
        let status = self.call(
            work_prompt(&prompt.preamble, &brief_text),
            &model,
            prompt.workdir.clone(),
            budget,
            &json,
            &errf,
            err,
        );
        let p = self.provider.as_ref();

        // Auth failure: no work happened; pause only this runner's queue.
        if p.is_auth_failure(&json) || p.is_auth_failure(&errf) {
            self.write_raw(&p.json_text(&json), err)?;
            self.restore_brief(err)?;
            self.pause(None, (self.deps.now)().0, err)?;
            drop(json_tmp);
            self.err_tmp = None;
            self.deps.notifier.critical(
                &format!("ai-brief [{}]: Auth Failure", self.decomp),
                &format!(
                    "{} deferred: re-authenticate this runner. Its queue is paused for the cooldown.",
                    self.brief_name
                ),
            );
            let _ = writeln!(
                out,
                "Auth failure. Brief restored to {}",
                ctx.tree
                    .briefs()
                    .join(stem_file("", &self.brief_stem, ".md"))
                    .display()
            );
            return Ok(DecomposeOutcome::AuthDeferred);
        }

        // Usage limit: the same, the runner paused until its reset.
        let now = (self.deps.now)().0;
        if let Some(limit) = call_limit(p, status, &json, &errf, now, self.deps.local_time) {
            let reset = effective_reset(limit.reset, now);
            let until = reset.map_or_else(
                || "the cooldown ends".to_owned(),
                |r| local_minute(r, self.deps.local_time),
            );
            self.write_raw(&p.json_text(&json), err)?;
            self.restore_brief(err)?;
            self.pause(Some(&limit), now, err)?;
            drop(json_tmp);
            self.err_tmp = None;
            self.deps.notifier.critical(
                &format!("ai-brief [{}]: Usage Limit", self.decomp),
                &format!(
                    "{} deferred: {} is paused until {until}.",
                    self.brief_name, self.decomp
                ),
            );
            let _ = writeln!(
                out,
                "Usage limit. Brief restored to {}",
                ctx.tree
                    .briefs()
                    .join(stem_file("", &self.brief_stem, ".md"))
                    .display()
            );
            return Ok(DecomposeOutcome::UsageLimitDeferred { reset });
        }

        if let Some(marker) = ctx.tree.cooldown_path(&self.decomp) {
            rm_f(&marker, err)?;
        }

        let mut result = result_text(p, &json);
        let raw = self.raw_file.display().to_string();

        if status != 0 && result.is_empty() {
            let reason = if status == 124 {
                format!("timed out after {timeout_min}m")
            } else {
                format!("interrupted (exit code {status})")
            };
            self.write_raw("", err)?;
            self.restore_brief(err)?;
            drop(json_tmp);
            self.err_tmp = None;
            self.notify_failed(&format!(
                "{} {reason}. Restored to briefs/. See {raw}",
                self.brief_name
            ));
            let _ = writeln!(out, "Failed: {reason}. Brief restored. Debug: {raw}");
            return Ok(DecomposeOutcome::Failed(BriefFailure::Interrupted {
                status,
            }));
        }

        if result.is_empty() {
            self.write_raw("", err)?;
            let stdout = std::fs::read(&json).unwrap_or_default();
            if !stdout.is_empty() {
                let mut block = b"\n_stdout:_\n```\n".to_vec();
                block.extend(stdout);
                block.extend_from_slice(b"```\n");
                self.append_raw(&block, err)?;
            }
            self.restore_brief(err)?;
            drop(json_tmp);
            self.err_tmp = None;
            self.notify_failed(&format!(
                "{} produced empty output. Restored to briefs/. See {raw}",
                self.brief_name
            ));
            let _ = writeln!(out, "Empty output. Brief restored. Debug: {raw}");
            return Ok(DecomposeOutcome::Failed(BriefFailure::Empty));
        }

        // Validate before extraction; one repair call within the same
        // budget, on the same provider and capture files.
        let criteria_draft = temp_file(err)?;
        let issues = criteria_issues(&result);
        if !issues.is_empty() {
            let _ = writeln!(out, "Acceptance criteria need repair:");
            let _ = writeln!(out, "{issues}");
            let original_draft = result.clone();
            let remaining = deadline - epoch_secs((self.deps.now)().0);
            let mut repair_status = 124;
            if remaining > 0 {
                let brief_now = std::fs::read(self.brief_file).unwrap_or_default();
                repair_status = self.call(
                    repair_prompt(&prompt.preamble, &brief_now, &issues, &original_draft),
                    &model,
                    prompt.workdir.clone(),
                    remaining as u64,
                    &json,
                    &errf,
                    err,
                );
            }
            let p = self.provider.as_ref();
            let mut repair_auth = 0;
            let mut repair_limit = false;
            if p.is_auth_failure(&json) || p.is_auth_failure(&errf) {
                self.pause(None, (self.deps.now)().0, err)?;
                repair_auth = 1;
            } else {
                let now = (self.deps.now)().0;
                if let Some(limit) =
                    call_limit(p, repair_status, &json, &errf, now, self.deps.local_time)
                {
                    self.pause(Some(&limit), now, err)?;
                    repair_limit = true;
                }
            }
            let (criteria, repair_output) = if repair_limit {
                (
                    format!("Criteria repair failed (exit {repair_status}, usage limit)."),
                    strip(&p.json_text(&json)).to_owned(),
                )
            } else if repair_status == 0 && repair_auth == 0 {
                result = result_text(p, &json);
                let mut criteria = criteria_issues(&result);
                if result.is_empty() || task_names(&original_draft) != task_names(&result) {
                    criteria = format!(
                        "Repair returned empty output or changed the batch's task filenames.\n{criteria}"
                    );
                }
                (criteria, result.clone())
            } else {
                (
                    format!(
                        "Criteria repair failed (exit {repair_status}, auth failure {repair_auth})."
                    ),
                    strip(&p.json_text(&json)).to_owned(),
                )
            };
            if !criteria.is_empty() {
                self.write_raw(&original_draft, err)?;
                let block = format!(
                    "\n## Initial criteria validation\n{issues}\n\n## Criteria repair validation\n{criteria}\n\n## Repair output\n{repair_output}\n"
                );
                self.append_raw(block.as_bytes(), err)?;
                self.restore_brief(err)?;
                drop(criteria_draft);
                drop(json_tmp);
                self.err_tmp = None;
                self.deps.notifier.critical(
                    &format!("ai-brief [{}]: Criteria Need Review", self.decomp),
                    &format!(
                        "{}: criteria repair did not pass. Brief restored. See {raw}",
                        self.brief_name
                    ),
                );
                let _ = writeln!(
                    out,
                    "Criteria validation failed. No tasks published. Brief restored. Debug: {raw}"
                );
                return Ok(DecomposeOutcome::Failed(BriefFailure::CriteriaRejected));
            }
            let _ = writeln!(out, "Acceptance criteria repair passed validation.");
        }
        drop(criteria_draft);

        let _ = writeln!(
            out,
            "Runner finished (exit {status}). Extracting task files..."
        );
        self.publish(&result, json_tmp, out, err)
    }

    /// One `ai_run`: the CLI status, 127 when it cannot be started.
    #[allow(clippy::too_many_arguments)]
    fn call(
        &self,
        prompt: String,
        model: &str,
        workdir: Option<PathBuf>,
        timeout_sec: u64,
        json: &Path,
        errf: &Path,
        err: &mut dyn Write,
    ) -> i32 {
        let req = RunRequest {
            prompt,
            model: model.to_owned(),
            workdir,
            timeout: Duration::from_secs(timeout_sec),
            json_out: json.to_path_buf(),
            err_out: errf.to_path_buf(),
            env: Vec::new(),
        };
        match self.provider.run(&req) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(err, "ai-brief: {}: {}", self.provider.name(), io_text(&e));
                127
            }
        }
    }

    /// Extraction, stamp, graph check, lint, archive.
    fn publish(
        &mut self,
        result: &str,
        json_tmp: NamedTempFile,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Step<DecomposeOutcome> {
        let tree = &self.ctx.tree;
        let backlog = tree.backlog_review();
        let raw = self.raw_file.display().to_string();

        // The only destination is the review queue; names lose every path
        // component.
        let text_tmp = temp_file(err)?;
        let manifest_tmp = temp_file(err)?;
        let manifest = extract_task_files(result.as_bytes(), &backlog).map_err(|e| {
            // gawk's fatal redirect error: the assignment fails with 2.
            abort(err, format!("{}: {}", backlog.display(), io_text(&e)), 2)
        })?;
        let n_files = manifest.len();
        drop(json_tmp);
        self.err_tmp = None;
        drop(text_tmp);

        if n_files == 0 {
            drop(manifest_tmp);
            self.write_raw(result, err)?;
            self.restore_brief(err)?;
            self.notify_failed(&format!(
                "{} produced no task files. Check {raw}",
                self.brief_name
            ));
            let _ = writeln!(
                out,
                "No ===TASK_FILE_BEGIN=== blocks found. Brief restored. Debug: {raw}"
            );
            return Ok(DecomposeOutcome::Failed(BriefFailure::NoTaskFiles));
        }

        for name in manifest.iter().filter(|n| !n.is_empty()) {
            let file = backlog.join(name);
            if !file.is_file() {
                continue;
            }
            stamp_runner_section(&file, &self.stamp).map_err(|e| abort_io(err, &file, &e))?;
        }

        let _graph_notes = temp_file(err)?;
        let graph = repair_brief_task_graph(&manifest, &backlog);
        if graph.fatal {
            // bash's shell dies inside the check (an empty task slug):
            // nothing rolled back, no `.raw`, no notification.
            return Err(abort(
                err,
                "repair_brief_task_graph: bad array subscript (empty task slug)".to_owned(),
                1,
            ));
        }
        if !graph.notes.is_empty() {
            let _ = writeln!(out, "Dependency graph:");
            let _ = out.write_all(&graph.notes);
        }
        if !graph.ok {
            self.rollback(&manifest, err)?;
            self.write_raw(result, err)?;
            let mut block = b"\n## Graph validation\n\n".to_vec();
            block.extend_from_slice(&graph.notes);
            self.append_raw(&block, err)?;
            self.restore_brief(err)?;
            self.notify_failed(&format!(
                "{} dependency graph is invalid (no root or cycle). Restored to briefs/. See {raw}",
                self.brief_name
            ));
            let _ = writeln!(
                out,
                "Invalid dependency graph. Brief restored. Debug: {raw}"
            );
            return Ok(DecomposeOutcome::Failed(BriefFailure::InvalidGraph));
        }
        let stripped = graph
            .notes
            .windows(b"dangling Depends-on".len())
            .any(|w| w == b"dangling Depends-on");
        let note = if stripped {
            " (dangling Depends-on stripped)"
        } else {
            ""
        };

        let n_stamped = manifest
            .iter()
            .filter(|n| !n.is_empty() && has_runner_line(&backlog.join(n)))
            .count();
        if n_stamped != n_files {
            self.rollback(&manifest, err)?;
            self.write_raw(result, err)?;
            self.restore_brief(err)?;
            self.notify_failed(&format!(
                "{}: only {n_stamped} of {n_files} tasks carry ## Runner. Restored to briefs/.",
                self.brief_name
            ));
            let _ = writeln!(
                out,
                "Runner stamp missing on {} task(s). Brief restored. Debug: {raw}",
                n_files as i64 - n_stamped as i64
            );
            return Ok(DecomposeOutcome::Failed(BriefFailure::StampMissing));
        }

        // Warnings only: the files go to a human either way.
        let mut n_warned = 0;
        for name in manifest.iter().filter(|n| !n.is_empty()) {
            let file = backlog.join(name);
            if !file.is_file() {
                continue;
            }
            let _ = lint_task_criteria(&file);
            if has_warnings_section(&file) {
                n_warned += 1;
            }
        }
        drop(manifest_tmp);

        // `mv` refuses to move a file onto itself.
        if std::fs::canonicalize(self.brief_file).is_ok_and(|p| p == realpath_m(&self.archive)) {
            return Err(abort(
                err,
                format!(
                    "'{}' and '{}' are the same file",
                    self.brief_file.display(),
                    self.archive.display()
                ),
                1,
            ));
        }
        mv(self.brief_file, &self.archive).map_err(|e| abort_io(err, self.brief_file, &e))?;
        rm_f(&self.raw_file, err)?;

        self.deps.notifier.normal(
            &format!("ai-brief [{}]: Brief Decomposed", self.decomp),
            &format!(
                "{} → {n_files} task(s) in backlog-for-review/ for runner {}{note}",
                self.brief_name, self.stamp
            ),
        );
        let _ = writeln!(
            out,
            "Wrote {n_files} task(s) to {}{note}",
            backlog.display()
        );
        let _ = writeln!(
            out,
            "All {n_stamped} task(s) stamped: ## Runner {}",
            self.stamp
        );
        if n_warned > 0 {
            let _ = writeln!(
                out,
                "Criteria lint: {n_warned} task(s) carry a ## Criteria Warnings section. Read it before promoting."
            );
        }
        let _ = writeln!(out, "Brief archived: {}", self.archive.display());
        let _ = writeln!(
            out,
            "REVIEW GATE: read them, then move the ones you want run into {}/",
            tree.inbox().display()
        );
        Ok(DecomposeOutcome::Published {
            tasks: n_files,
            warned: n_warned,
            stripped,
        })
    }
}
