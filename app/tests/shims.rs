//! Every file in `shims/` is one shim: executable, and exactly `#!/bin/sh`
//! then the shim line naming its own script. The parity harness
//! (`tests/parity/run`) swaps these files into the bash tree, so a drift here
//! would test something other than `ai`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

#[test]
fn shims_are_one_line() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../shims");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .expect("shims/ is readable")
        .map(|e| {
            e.expect("entry")
                .file_name()
                .into_string()
                .expect("UTF-8 name")
        })
        .collect();
    names.sort();
    assert!(
        names.iter().any(|n| n == "ai-ask"),
        "shims/ holds no ai-ask: {names:?}"
    );
    for name in &names {
        let path = dir.join(name);
        let meta = fs::metadata(&path).expect("metadata");
        assert!(meta.is_file(), "{name} is not a regular file");
        assert_ne!(
            meta.permissions().mode() & 0o100,
            0,
            "{name} is not executable"
        );
        let want = format!(
            "#!/bin/sh\nAI_SCRIPT_DIR=\"$(dirname \"$(realpath \"$0\")\")\" exec ai legacy:{name} -- \"$@\"\n"
        );
        let got = fs::read_to_string(&path).expect("UTF-8 shim");
        assert_eq!(got, want, "{name} is not the one-line shim");
    }
}

/// `tests/parity/ported.txt` names exactly the files of `shims/`, each once.
/// A script missing from it would keep its bash original in the parity
/// tree, and its gate files would pass on bash; a name with no shim fails
/// the harness. Read as the harness reads it: blank lines skipped, the last
/// line with or without its newline.
#[test]
fn ported_list_is_the_shims() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut shims: Vec<String> = fs::read_dir(root.join("shims"))
        .expect("shims/ is readable")
        .map(|e| {
            e.expect("entry")
                .file_name()
                .into_string()
                .expect("UTF-8 name")
        })
        .collect();
    shims.sort();
    let list = fs::read_to_string(root.join("tests/parity/ported.txt")).expect("ported.txt");
    let mut ported: Vec<String> = list
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    ported.sort();
    let mut unique = ported.clone();
    unique.dedup();
    assert_eq!(unique, ported, "ported.txt names a script twice");
    let unported: Vec<&String> = shims.iter().filter(|s| !ported.contains(s)).collect();
    let unshimmed: Vec<&String> = ported.iter().filter(|p| !shims.contains(p)).collect();
    assert!(
        unported.is_empty(),
        "shims missing from ported.txt: {unported:?}"
    );
    assert!(
        unshimmed.is_empty(),
        "ported.txt names scripts with no shim: {unshimmed:?}"
    );
}

/// `tests/parity/bash-only.txt` names exactly the two white-box brief files
/// that cut functions out of `ai-brief`'s source (user decision U1): each with
/// a non-empty `  # <reason>`, each present in the reference tests, neither a
/// gate (a gate runs on the mixed tree).
#[test]
fn bash_only_pinned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let list = fs::read_to_string(root.join("tests/parity/bash-only.txt")).expect("bash-only.txt");
    let gates = fs::read_to_string(root.join("tests/parity/gates.txt")).expect("gates.txt");
    let mut names = Vec::new();
    for line in list.lines().filter(|l| !l.is_empty()) {
        let (name, reason) = line
            .split_once("  # ")
            .unwrap_or_else(|| panic!("no `  # <reason>` on {line:?}"));
        assert!(!reason.trim().is_empty(), "empty reason on {name}");
        assert!(
            !name.contains(char::is_whitespace),
            "name with whitespace: {name:?}"
        );
        names.push(name.to_string());
    }
    names.sort();
    assert_eq!(names, ["test_brief_criteria.py", "test_criteria_lint.sh"]);
    for name in &names {
        assert!(
            root.join("reference/ai-utils/tests").join(name).is_file(),
            "{name} is not in reference/ai-utils/tests/"
        );
        assert!(
            !gates.lines().any(|g| g == name),
            "{name} is in gates.txt"
        );
    }
}
