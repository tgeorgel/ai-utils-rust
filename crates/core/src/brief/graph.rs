//! The dependency-graph check of a just-emitted batch: lib.sh's
//! `strip_depends_on_section` (l.638) and `repair_brief_task_graph` (l.655).

use crate::taskedit::{replace, require_file, strip_section};
use crate::taskfile::{depends_on_from_task_file, task_slug_from_name};
use std::collections::{HashMap, HashSet};
use std::io;
use std::io::Write;
use std::path::Path;

/// `strip_depends_on_section`: every `## Depends-on` section (the exact
/// heading) removed, the file rewritten through `<file>.tmp`. An error when
/// the path is not a regular file (bash `return 1`).
pub fn strip_depends_on_section(path: &Path) -> io::Result<()> {
    require_file(path)?;
    let bytes = std::fs::read(path)?;
    replace(path, &strip_section(&bytes, b"## Depends-on"))
}

/// What `repair_brief_task_graph` prints on stdout, and its status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphResult {
    pub notes: Vec<u8>,
    /// bash's `return 0`: the graph can run.
    pub ok: bool,
    /// bash's shell died instead of returning: an emitted name whose slug is
    /// empty (`2026-12-07_.md`) makes `emitted[""]=1` a "bad array
    /// subscript", which exits the calling shell with status 1 (stderr
    /// only, `set +e` does not help). `ok` is false and `notes` empty.
    pub fatal: bool,
}

/// `basename "$base" .md`.
fn basename_md(name: &str) -> &str {
    let trimmed = name.trim_end_matches('/');
    let base = if trimmed.is_empty() {
        if name.is_empty() { "" } else { "/" }
    } else {
        trimmed.rsplit('/').next().unwrap_or(trimmed)
    };
    match base.strip_suffix(".md") {
        Some(stem) if !stem.is_empty() => stem,
        _ => base,
    }
}

/// `repair_brief_task_graph MANIFEST DIR`: over the manifest's names (empty
/// lines and names that are not regular files in `dir` skipped, repeats kept
/// in every pass):
/// 1. each name's slug and its full name (`basename .md`) count as emitted;
/// 2. a `## Depends-on` value (one `.md` suffix removed) that was not
///    emitted is reported and its section stripped;
/// 3. the dependencies are read again: a task with none is a root (a
///    repeated name counts each time), the others point at their value's
///    slug.
///
/// Fails with no root, then on a cycle. The cycle line names the first slug
/// whose walk loops, in manifest order (bash: in hash order). `ok: false`
/// and no notes when `dir` is not a directory. See [`GraphResult::fatal`]
/// for an empty slug.
pub fn repair_brief_task_graph(manifest: &[String], dir: &Path) -> GraphResult {
    let mut notes = Vec::new();
    if !dir.is_dir() {
        return GraphResult {
            notes,
            ok: false,
            fatal: false,
        };
    }
    let present: Vec<(&str, std::path::PathBuf)> = manifest
        .iter()
        .filter(|b| !b.is_empty())
        .map(|b| (b.as_str(), dir.join(b)))
        .filter(|(_, f)| f.is_file())
        .collect();
    let dep_of_file = |f: &Path| {
        depends_on_from_task_file(f).map(|d| d.strip_suffix(".md").map(str::to_owned).unwrap_or(d))
    };

    if present
        .iter()
        .any(|(b, _)| task_slug_from_name(b).is_empty())
    {
        return GraphResult {
            notes,
            ok: false,
            fatal: true,
        };
    }

    let mut emitted: HashSet<String> = HashSet::new();
    for (base, _) in &present {
        emitted.insert(task_slug_from_name(base));
        emitted.insert(basename_md(base).to_owned());
    }

    let mut dangling = 0;
    for (base, file) in &present {
        let Some(dep) = dep_of_file(file).filter(|d| !d.is_empty()) else {
            continue;
        };
        if !emitted.contains(&dep) {
            let _ = writeln!(
                notes,
                "stripped dangling Depends-on '{dep}' from {base} (slug was not emitted)"
            );
            // bash runs this pass under `set +e`: a failed strip is ignored.
            let _ = strip_depends_on_section(file);
            dangling += 1;
        }
    }

    let mut dep_of: HashMap<String, String> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut roots = 0;
    for (base, file) in &present {
        let slug = task_slug_from_name(base);
        let short = match dep_of_file(file).filter(|d| !d.is_empty()) {
            Some(dep) => task_slug_from_name(&dep),
            None => {
                roots += 1;
                String::new()
            }
        };
        if !dep_of.contains_key(&slug) {
            order.push(slug.clone());
        }
        dep_of.insert(slug, short);
    }

    if roots == 0 {
        let _ = writeln!(
            notes,
            "invalid graph: every task has ## Depends-on (no root that can run first)"
        );
        return GraphResult {
            notes,
            ok: false,
            fatal: false,
        };
    }

    for slug in &order {
        let mut walked: HashSet<&str> = HashSet::new();
        let mut node = slug.as_str();
        while !node.is_empty() {
            if !walked.insert(node) {
                let _ = writeln!(notes, "invalid graph: dependency cycle involving '{slug}'");
                return GraphResult {
                    notes,
                    ok: false,
                    fatal: false,
                };
            }
            node = dep_of.get(node).map_or("", String::as_str);
        }
    }

    if dangling > 0 {
        let _ = writeln!(
            notes,
            "repaired {dangling} dangling Depends-on; {roots} root task(s) remain"
        );
    }
    GraphResult {
        notes,
        ok: true,
        fatal: false,
    }
}
