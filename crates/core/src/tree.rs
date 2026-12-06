//! Layout of the tasks tree: the same directory and file names as the bash
//! tool (`reference/ai-utils/lib.sh` lines 15–42, `ai-history` `HISTORY_DIR`).
//!
//! Building a path never touches the disk.

use std::path::{Path, PathBuf};

/// Root of the pipeline (`TASKS_DIR` in the bash tool).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub root: PathBuf,
}

impl Tree {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn at(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.root.join(rel)
    }

    pub fn inbox(&self) -> PathBuf {
        self.at("inbox")
    }
    pub fn run(&self) -> PathBuf {
        self.at("run")
    }
    pub fn done(&self) -> PathBuf {
        self.at("done")
    }
    pub fn review(&self) -> PathBuf {
        self.at("review")
    }
    pub fn projects(&self) -> PathBuf {
        self.at("projects")
    }
    pub fn briefs(&self) -> PathBuf {
        self.at("briefs")
    }
    pub fn briefs_done(&self) -> PathBuf {
        self.at("briefs/done")
    }
    pub fn backlog_review(&self) -> PathBuf {
        self.at("backlog-for-review")
    }
    pub fn locks(&self) -> PathBuf {
        self.at(".locks")
    }
    pub fn precondition(&self) -> PathBuf {
        self.at(".precondition")
    }
    pub fn done_log(&self) -> PathBuf {
        self.at("DONE.md")
    }
    pub fn scheduled(&self) -> PathBuf {
        self.at("scheduled")
    }
    pub fn sched_state(&self) -> PathBuf {
        self.at("scheduled/.state")
    }
    pub fn suggestions(&self) -> PathBuf {
        self.at("suggestions")
    }
    pub fn backlog(&self) -> PathBuf {
        self.at("backlog")
    }
    pub fn history(&self) -> PathBuf {
        self.at(".history")
    }

    /// `cooldown_path <runner>`: `<root>/.auth-cooldown-<runner>`, one marker
    /// per runner. `None` when the normalised name is empty (bash returns 1).
    pub fn cooldown_path(&self, runner: &str) -> Option<PathBuf> {
        let runner = normalise_name(runner)?;
        Some(self.at(format!(".auth-cooldown-{runner}")))
    }

    /// `agent_memory_path <slug>`: `<root>/scheduled/.state/<slug>.memory.md`.
    /// `None` when the normalised slug is empty (bash returns 1).
    pub fn agent_memory_path(&self, slug: &str) -> Option<PathBuf> {
        let slug = normalise_name(slug)?;
        // String concatenation like bash: `Path::join` would let a slug that
        // starts with `/` replace the base directory.
        let mut p = self.sched_state().into_os_string();
        p.push(format!("/{slug}.memory.md"));
        Some(PathBuf::from(p))
    }
}

/// `tr -d '[:space:]' | tr '[:upper:]' '[:lower:]'` in the C locale: drops
/// space, `\t`, `\n`, `\v`, `\f`, `\r`, lowercases ASCII only.
fn normalise_name(s: &str) -> Option<String> {
    let out: String = s
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (!out.is_empty()).then_some(out)
}
