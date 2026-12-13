//! The constraint: in `app`, only `src/legacy/env.rs` and `src/env/` read
//! the process environment (or the cwd, or the running binary's path).
//! Every other source file under `src/` is searched for the calls that do.

use std::fs;
use std::path::{Path, PathBuf};

/// The calls that read the environment, the cwd or the binary's path.
/// `vars(` also catches `vars_os(`.
const READERS: [&str; 5] = ["env::var", "var_os", "vars(", "current_exe", "current_dir"];

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn only_env_modules_read_the_environment() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    assert!(files.len() > 5, "no sources found under {}", src.display());
    let mut hits = Vec::new();
    for file in &files {
        let rel = file.strip_prefix(&src).unwrap();
        if rel == Path::new("legacy/env.rs") || rel.starts_with("env") {
            continue;
        }
        let text = fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            if READERS.iter().any(|r| line.contains(r)) {
                hits.push(format!("src/{}:{}: {}", rel.display(), n + 1, line.trim()));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "environment read outside env/:\n{}",
        hits.join("\n")
    );
}
