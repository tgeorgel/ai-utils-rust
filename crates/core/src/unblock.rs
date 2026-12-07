//! `ai-task --unblock <slug>` (l.411-503): the one supported way out of
//! `review/`. A file move that resets the retry counter; no provider, no
//! agent call. The task file is not judged: an unrepaired task comes back to
//! `review/` on its next evaluation.

use crate::locks::lock_exclusive;
use crate::queue::{DepLocation, blocked_inbox_tasks, locate_dep_slug};
use crate::sweep::claim_move;
use crate::taskfile::{retries_from_task_file, set_retries};
use crate::tree::Tree;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnblockOutcome {
    /// Moved to `inbox/` (`file` is the new path); `also` lists the inbox
    /// tasks that were waiting on it in `review/`.
    Unblocked {
        file: PathBuf,
        old_retries: u32,
        also: Vec<String>,
    },
    /// The slug is empty once path components and `.md` are stripped.
    NoSlug,
    /// Nothing in `review/` matches; `location` says where the slug is.
    NotInReview { location: DepLocation },
    /// Several dated attempts match: refused, never resolved.
    Ambiguous(Vec<PathBuf>),
    /// The inbox lock (or the move under it) failed. The retry counter has
    /// already been reset, as in bash.
    LockBusy,
}

/// The process exit status of an unblock.
pub fn exit_code(o: &UnblockOutcome) -> u8 {
    match o {
        UnblockOutcome::Unblocked { .. } => 0,
        _ => 1,
    }
}

/// `basename "${slug%.md}"`.
pub(crate) fn clean_slug(raw: &str) -> String {
    let s = raw.strip_suffix(".md").unwrap_or(raw);
    let t = s.trim_end_matches('/');
    if t.is_empty() {
        return if s.is_empty() { "" } else { "/" }.to_owned();
    }
    t.rsplit('/').next().unwrap_or(t).to_owned()
}

/// `fnmatch` as `find -name` uses it: `*`, `?`, `[...]` (with `!`/`^`
/// negation and ranges) and backslash escapes.
pub(crate) fn fnmatch(p: &[u8], s: &[u8]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|i| fnmatch(rest, &s[i..])),
        Some((b'?', rest)) => !s.is_empty() && fnmatch(rest, &s[1..]),
        Some((b'[', rest)) => {
            let Some((&c, srest)) = s.split_first() else {
                return false;
            };
            match bracket(rest, c) {
                Some((hit, after)) => hit && fnmatch(after, srest),
                // No closing bracket: a literal `[`.
                None => c == b'[' && fnmatch(rest, srest),
            }
        }
        Some((b'\\', rest)) if !rest.is_empty() => {
            s.first() == Some(&rest[0]) && fnmatch(&rest[1..], &s[1..])
        }
        Some((&c, rest)) => s.first() == Some(&c) && fnmatch(rest, &s[1..]),
    }
}

/// Matches `c` against a bracket expression whose `[` is already consumed.
/// Returns (matched, pattern after `]`), or `None` when unterminated.
fn bracket(p: &[u8], c: u8) -> Option<(bool, &[u8])> {
    let (neg, mut i) = match p.first() {
        Some(b'!' | b'^') => (true, 1),
        _ => (false, 0),
    };
    let mut hit = false;
    let mut first = true;
    loop {
        let &b = p.get(i)?;
        if b == b']' && !first {
            return Some((hit != neg, &p[i + 1..]));
        }
        first = false;
        let lo = if b == b'\\' {
            i += 1;
            *p.get(i)?
        } else {
            b
        };
        if p.get(i + 1) == Some(&b'-') && p.get(i + 2).is_some_and(|&h| h != b']') {
            let hi = p[i + 2];
            hit |= (lo..=hi).contains(&c);
            i += 3;
        } else {
            hit |= lo == c;
            i += 1;
        }
    }
}

/// `unblock` mode. `slug` is the argument as typed; `lock_wait` is the
/// inbox lock wait (30 s in production).
pub fn unblock(
    tree: &Tree,
    slug: &str,
    lock_wait: Duration,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> UnblockOutcome {
    for d in [tree.inbox(), tree.review(), tree.locks()] {
        let _ = fs::create_dir_all(d);
    }
    let slug = clean_slug(slug);
    if slug.is_empty() {
        let _ = writeln!(err, "--unblock requires a task slug.");
        return UnblockOutcome::NoSlug;
    }

    let review = tree.review();
    let (plain, dated) = (format!("{slug}.md"), format!("*_{slug}.md"));
    let mut matches: Vec<PathBuf> = fs::read_dir(&review)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            e.path().symlink_metadata().is_ok_and(|m| m.is_file())
                && (fnmatch(plain.as_bytes(), name.as_bytes())
                    || fnmatch(dated.as_bytes(), name.as_bytes()))
        })
        .map(|e| e.path())
        .collect();
    matches.sort_by(|a, b| {
        a.as_os_str()
            .as_encoded_bytes()
            .cmp(b.as_os_str().as_encoded_bytes())
    });

    if matches.is_empty() {
        let _ = writeln!(err, "No task matching '{slug}' in {}.", review.display());
        let location = locate_dep_slug(tree, &slug);
        match location {
            DepLocation::Missing => {
                let _ = writeln!(err, "That slug is nowhere in the pipeline.");
            }
            l => {
                let _ = writeln!(err, "It is currently in: {}/", l.as_str());
            }
        }
        return UnblockOutcome::NotInReview { location };
    }
    if matches.len() > 1 {
        let _ = writeln!(
            err,
            "Ambiguous: '{slug}' matches {} files in {}.",
            matches.len(),
            review.display()
        );
        for m in &matches {
            let _ = writeln!(err, "  - {}", m.display());
        }
        let _ = writeln!(err, "Pass the full basename instead.");
        return UnblockOutcome::Ambiguous(matches);
    }

    let review_file = matches.remove(0);
    let base = review_file.file_name().unwrap_or_default().to_owned();

    // Collected before the move: afterwards the dependency resolves to
    // inbox/ and there would be nothing left to report.
    let also: Vec<String> = blocked_inbox_tasks(tree)
        .into_iter()
        .filter(|b| b.loc == DepLocation::Review && b.dep == slug)
        .map(|b| b.task)
        .collect();

    let old_retries = retries_from_task_file(&review_file).unwrap_or(0);
    // Before the lock, as in bash: a busy lock still leaves the reset done.
    let _ = set_retries(&review_file, 0);

    let dest = tree.inbox().join(&base);
    let moved = lock_exclusive(&tree.inbox_lock(), lock_wait)
        .ok()
        .and_then(|_guard| claim_move(&review_file, &dest).ok());
    if moved.is_none() {
        let _ = writeln!(
            err,
            "Could not take the inbox lock (waited {}s). Nothing moved.",
            lock_wait.as_secs()
        );
        return UnblockOutcome::LockBusy;
    }

    let base = base.to_string_lossy();
    let _ = writeln!(out, "Unblocked: {base}");
    let _ = writeln!(out, "  review/ → inbox/");
    let _ = writeln!(out, "  ## Retries reset: {old_retries} → 0");
    if !also.is_empty() {
        let _ = writeln!(out, "  also unblocks:");
        for t in &also {
            let _ = writeln!(out, "  - {t}");
        }
    }
    let _ = writeln!(
        out,
        "Note: nothing here checked the task file. If the reason it reached"
    );
    let _ = writeln!(
        out,
        "review/ is still in it, the next evaluation sends it straight back."
    );
    UnblockOutcome::Unblocked {
        file: dest,
        old_retries,
        also,
    }
}
