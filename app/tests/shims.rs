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
