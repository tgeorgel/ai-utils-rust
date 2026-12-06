#[macro_use]
mod support;

use ai_core::locks::*;
use ai_core::tree::Tree;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn lock_paths() {
    let t = Tree::new("/t");
    assert_eq!(
        t.inbox_lock(),
        std::path::PathBuf::from("/t/.locks/inbox.lock")
    );
    assert_eq!(
        t.project_lock("demo-proj"),
        std::path::PathBuf::from("/t/.locks/demo-proj.lock")
    );
}

#[test]
fn creates_dir_and_file() {
    let dir = tempfile::tempdir().unwrap();
    let tree = Tree::new(dir.path());
    let g = lock_exclusive(&tree.project_lock("p"), Duration::from_secs(1)).unwrap();
    assert!(tree.locks().join("p.lock").is_file());
    drop(g);
}

#[test]
fn second_holder_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = Tree::new(dir.path()).inbox_lock();
    let g = lock_exclusive(&path, Duration::from_secs(1)).unwrap();
    let p2 = path.clone();
    let start = Instant::now();
    let r = std::thread::spawn(move || lock_exclusive(&p2, Duration::from_millis(200)).map(|_| ()))
        .join()
        .unwrap();
    assert!(matches!(r, Err(LockError::Timeout)), "{r:?}");
    assert!(start.elapsed() >= Duration::from_millis(200));
    assert!(try_lock(&path).unwrap().is_none());
    drop(g);
    assert!(try_lock(&path).unwrap().is_some());
    lock_exclusive(&path, Duration::from_millis(200)).unwrap();
}

#[test]
fn waiter_gets_lock_when_released() {
    let dir = tempfile::tempdir().unwrap();
    let path = Tree::new(dir.path()).inbox_lock();
    let g = lock_exclusive(&path, Duration::ZERO).unwrap();
    let p2 = path.clone();
    let h = std::thread::spawn(move || lock_exclusive(&p2, Duration::from_secs(5)).is_ok());
    std::thread::sleep(Duration::from_millis(150));
    drop(g);
    assert!(h.join().unwrap());
}

#[test]
fn interop_rust_blocks_bash() {
    bashref_test!();
    let dir = tempfile::tempdir().unwrap();
    let path = Tree::new(dir.path()).project_lock("p");
    let flock_n = || {
        Command::new("flock")
            .arg("-n")
            .arg(&path)
            .arg("true")
            .status()
            .unwrap()
            .code()
    };
    let g = lock_exclusive(&path, Duration::from_secs(1)).unwrap();
    assert_eq!(flock_n(), Some(1));
    drop(g);
    assert_eq!(flock_n(), Some(0));
}

#[test]
fn interop_bash_blocks_rust() {
    bashref_test!();
    let dir = tempfile::tempdir().unwrap();
    let path = Tree::new(dir.path()).project_lock("p");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let ready = dir.path().join("ready");
    let mut child = Command::new("bash")
        .args(["-c", r#"exec 9>"$1"; flock 9; : > "$2"; sleep 2"#, "_"])
        .arg(&path)
        .arg(&ready)
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !ready.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "bash never took the lock"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(try_lock(&path).unwrap().is_none());
    child.wait().unwrap();
    assert!(try_lock(&path).unwrap().is_some());
}

#[test]
fn huge_wait_does_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let path = Tree::new(dir.path()).inbox_lock();
    let g = lock_exclusive(&path, Duration::MAX).unwrap();
    drop(g);
}
