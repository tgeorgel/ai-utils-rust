mod support;

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use support::ai;

/// Every path under `root`, relative to it, sorted.
fn tree(root: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            out.push(path.strip_prefix(root).unwrap().to_path_buf());
            if path.is_dir() && !path.is_symlink() {
                walk(root, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn boot_creates_config_dir_only() {
    let home = tempfile::tempdir().unwrap();
    let tasks = tempfile::tempdir().unwrap();

    let out = ai(home.path(), tasks.path()).arg("list").output().unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    let dir = home.path().join(".config/ai-utils");
    assert!(dir.is_dir());
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(
        tree(home.path()),
        [PathBuf::from(".config"), PathBuf::from(".config/ai-utils")]
    );
}

#[test]
fn boot_keeps_existing_dir_mode() {
    let home = tempfile::tempdir().unwrap();
    let tasks = tempfile::tempdir().unwrap();
    let dir = home.path().join(".config/ai-utils");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(&dir)
        .unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();

    let out = ai(home.path(), tasks.path()).arg("list").output().unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(mode(&dir), 0o755);
}

/// D4: the app reads no `.env`. Commands run in the caller's project
/// directories, which may hold one meant for something else.
#[test]
fn boot_ignores_dotenv_in_cwd() {
    let home = tempfile::tempdir().unwrap();
    let tasks = tempfile::tempdir().unwrap();
    fs::write(home.path().join(".env"), "APP_DEBUG=maybe\n").unwrap();

    let out = ai(home.path(), tasks.path()).arg("list").output().unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

#[test]
#[ignore = "Task 4"]
fn list_names_ask_commands() {
    let home = tempfile::tempdir().unwrap();
    let tasks = tempfile::tempdir().unwrap();

    let out = ai(home.path(), tasks.path()).arg("list").output().unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("legacy:ai-ask"), "{stdout}");
    assert!(stdout.contains("agent:ask"), "{stdout}");
}
