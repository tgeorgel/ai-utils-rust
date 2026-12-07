//! The two runners of `ai-brief` (l.90–143) and the `## Runner` stamp
//! (`stamp_runner_section`, l.145).
//!
//! The decomposition runner acts now (`--runner`, else `default_runner`);
//! the stamp runner executes the emitted tasks (the brief's `## Runner`,
//! else `--runner`, else `default_runner`).

use super::text::{is_space, records};
use crate::ctx::Ctx;
use crate::taskedit::{replace, require_file, strip_section};
use crate::taskfile::runner_raw;
use std::io;
use std::path::Path;

/// `norm_runner`: `tr -d '[:space:]' | tr '[:upper:]' '[:lower:]'` (C locale).
fn norm_runner(r: &str) -> String {
    r.chars()
        .filter(|c| !(c.is_ascii() && is_space(*c as u8)))
        .collect::<String>()
        .to_ascii_lowercase()
}

fn non_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

/// `resolve_invocation_runner`: `norm_runner "${RUNNER_FLAG:-${default_runner:-}}"`,
/// `None` when that is empty (bash returns 1). A set flag wins even when it
/// normalises to nothing.
pub fn resolve_invocation_runner(ctx: &Ctx, flag: Option<&str>) -> Option<String> {
    let raw = match flag.filter(|f| !f.is_empty()) {
        Some(f) => f.to_owned(),
        None => ctx.cfg.default_runner().unwrap_or_default(),
    };
    non_empty(norm_runner(&raw))
}

/// `resolve_stamp_runner`: the brief's `## Runner` (`runner_section_of`:
/// empty when the brief cannot be read), else the flag, else
/// `default_runner`, then normalised; `None` when empty. The first non-empty
/// source wins before normalisation, as in bash.
pub fn resolve_stamp_runner(ctx: &Ctx, brief: &Path, flag: Option<&str>) -> Option<String> {
    let section = std::fs::read(brief)
        .map(|b| runner_raw(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let raw = if !section.is_empty() {
        section
    } else if let Some(f) = flag.filter(|f| !f.is_empty()) {
        f.to_owned()
    } else {
        ctx.cfg.default_runner().unwrap_or_default()
    };
    non_empty(norm_runner(&raw))
}

/// `/^## Project([[:space:]]|$)/`.
fn is_project(line: &[u8]) -> bool {
    match line.strip_prefix(b"## Project") {
        Some([]) => true,
        Some([b, ..]) => is_space(*b),
        None => false,
    }
}

/// `stamp_runner_section`: every `## Runner` section removed (the exact
/// heading: `## Runners` stays), then `## Runner\n<runner>\n\n` inserted
/// before the first `## ` heading after a `## Project` heading, or
/// `\n## Runner\n<runner>\n` appended when the project block runs to the
/// end; with no `## Project` heading, `## Runner\n<runner>\n\n` goes on top.
/// The file is rewritten through `<file>.tmp`. An error when the path is not
/// a regular file (bash `return 1`).
///
/// bash passes the runner with `awk -v`, which would expand backslash
/// escapes in the project branch; runner names are provider file names and
/// are written verbatim here.
pub fn stamp_runner_section(path: &Path, runner: &str) -> io::Result<()> {
    require_file(path)?;
    let stripped = strip_section(&std::fs::read(path)?, b"## Runner");
    let block = format!("## Runner\n{runner}\n\n");
    let lines = records(&stripped);
    let mut out = Vec::with_capacity(stripped.len() + block.len() + 1);
    if lines.iter().any(|l| is_project(l)) {
        let (mut done, mut inproj) = (false, false);
        for line in lines {
            if !done && inproj && line.starts_with(b"## ") {
                out.extend_from_slice(block.as_bytes());
                done = true;
            }
            out.extend_from_slice(line);
            out.push(b'\n');
            if is_project(line) {
                inproj = true;
            }
        }
        if !done {
            out.extend_from_slice(format!("\n## Runner\n{runner}\n").as_bytes());
        }
    } else {
        out.extend_from_slice(block.as_bytes());
        out.extend_from_slice(&stripped);
    }
    replace(path, &out)
}
