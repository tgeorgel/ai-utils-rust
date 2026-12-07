//! Helpers shared by the byte-level differentials (`propose_diff`,
//! `ask_diff`): comparing two sides, bash's diagnostic prefix, and the
//! lossy-prompt mask.

use super::propose::{Bytes, Call};
use std::fmt::Debug;
use std::fs;

/// `assert_eq!`, but a large mismatch is written to
/// `target/<dir>/{rust,bash}.txt` instead of diffed in memory (a character
/// diff of 60 KB prompts exhausts memory).
pub fn same<T: PartialEq + Debug>(rust: &T, bash: &T, what: &str, dir: &str) {
    if rust == bash {
        return;
    }
    let (r, b) = (format!("{rust:#?}"), format!("{bash:#?}"));
    if r.len() + b.len() < 40_000 {
        pretty_assertions::assert_eq!(rust, bash, "{what}");
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("rust.txt"), &r).unwrap();
    fs::write(dir.join("bash.txt"), &b).unwrap();
    panic!("{what}: sides differ, see {}", dir.display());
}

/// Bash's own diagnostics name the script and line
/// (`<TREE>/app/<script>: line 310: …`); Rust prints `<script>: …`. Read
/// the first as the second, on bytes (nothing else in `stderr` changes).
pub fn bash_prefix(stderr: &mut Bytes, script: &str) {
    let re = regex::bytes::Regex::new(&format!(
        r"(?m)^<TREE>/app/{}: line [0-9]+: ",
        regex::escape(script)
    ))
    .unwrap();
    let with = format!("{script}: ");
    stderr.0 = re.replace_all(&stderr.0, with.as_bytes()).into_owned();
}

/// The prompt reaches the provider as a `String`: a byte cut through a
/// character is U+FFFD there (the lossy-prompt family, recorded). Every
/// bash prompt must really be cut (not UTF-8) for the case to mean
/// something; both sides are then compared as `from_utf8_lossy` reads them.
pub fn lossy_prompts(bash: &mut [Call], rust: &mut [Call]) {
    for c in bash.iter() {
        assert!(std::str::from_utf8(&c.prompt.0).is_err(), "no cut prompt");
    }
    for c in bash.iter_mut().chain(rust.iter_mut()) {
        c.prompt = Bytes(
            String::from_utf8_lossy(&c.prompt.0)
                .into_owned()
                .into_bytes(),
        );
    }
}
