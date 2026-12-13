use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use ai_app::env::home_from_vars;
use ai_app::legacy::{LegacyEnv, local_time};

fn env_from(vars: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> + use<> {
    let map: HashMap<String, OsString> = vars
        .iter()
        .map(|(k, v)| (k.to_string(), v.as_os_str().to_owned()))
        .collect();
    move |k| map.get(k).cloned()
}

#[test]
fn legacy_env_reads_script_dir_config() {
    let d = tempfile::tempdir().unwrap();
    let script = d.path().join("s");
    let home = d.path().join("h");
    let (t1, t2) = (d.path().join("t1"), d.path().join("t2"));
    fs::create_dir_all(&script).unwrap();
    fs::write(
        script.join("config"),
        format!("tasks_dir={}\n", t1.display()),
    )
    .unwrap();

    let get = env_from(&[("AI_SCRIPT_DIR", &script), ("HOME", &home)]);
    let env = LegacyEnv::from_vars(&get, "ai-ask").unwrap();
    assert_eq!(env.ctx().tree.inbox(), t1.join("inbox"));

    let get = env_from(&[
        ("AI_SCRIPT_DIR", &script),
        ("HOME", &home),
        ("TASKS_DIR", &t2),
    ]);
    let env = LegacyEnv::from_vars(&get, "ai-ask").unwrap();
    assert_eq!(env.ctx().tree.inbox(), t2.join("inbox"));

    let bare = d.path().join("bare");
    fs::create_dir_all(&bare).unwrap();
    let get = env_from(&[("AI_SCRIPT_DIR", &bare), ("HOME", &home)]);
    let env = LegacyEnv::from_vars(&get, "ai-ask").unwrap();
    assert_eq!(env.ctx().tree.inbox(), home.join("tasks/inbox"));
    assert_eq!(env.default_agents_root(), bare.join("agents"));
}

/// `AI_RUNNER` and the worktree triple, as `ai-eval` reads them: each
/// variable to its own field, and an empty `AI_RUNNER` or `AI_WORKTREE`
/// unset (`${VAR:-}`).
#[test]
fn legacy_env_run_variables() {
    let d = tempfile::tempdir().unwrap();
    let (wt, main, empty) = (Path::new("/wt"), Path::new("/main"), Path::new(""));
    let get = env_from(&[
        ("AI_SCRIPT_DIR", d.path()),
        ("AI_RUNNER", Path::new("beta")),
        ("AI_WORKTREE", wt),
        ("AI_MAIN_WORKDIR", main),
        ("AI_CONTAINER_PATH", Path::new("/c")),
    ]);
    let env = LegacyEnv::from_vars(&get, "ai-eval").unwrap();
    assert_eq!(env.ai_runner().as_deref(), Some("beta"));
    let w = env.worktree_inputs().unwrap();
    assert_eq!(w.worktree, wt);
    assert_eq!(w.main_workdir, main);
    assert_eq!(w.container_path, "/c");

    // Only AI_WORKTREE set: the others are empty, for core to refuse.
    let get = env_from(&[("AI_SCRIPT_DIR", d.path()), ("AI_WORKTREE", wt)]);
    let w = LegacyEnv::from_vars(&get, "ai-eval")
        .unwrap()
        .worktree_inputs()
        .unwrap();
    assert_eq!(w.main_workdir, empty);
    assert_eq!(w.container_path, "");

    for vars in [
        vec![("AI_SCRIPT_DIR", d.path())],
        vec![
            ("AI_SCRIPT_DIR", d.path()),
            ("AI_RUNNER", empty),
            ("AI_WORKTREE", empty),
            ("AI_MAIN_WORKDIR", main),
        ],
    ] {
        let env = LegacyEnv::from_vars(&env_from(&vars), "ai-eval").unwrap();
        assert_eq!(env.ai_runner(), None, "{vars:?}");
        assert!(env.worktree_inputs().is_none(), "{vars:?}");
    }
}

#[test]
fn legacy_env_providers_beside_shim() {
    let d = tempfile::tempdir().unwrap();
    let script = d.path().join("s");
    fs::create_dir_all(&script).unwrap();
    fs::write(script.join("config"), "providers_dir=/elsewhere\n").unwrap();
    let get = env_from(&[("AI_SCRIPT_DIR", &script), ("HOME", d.path())]);
    let ctx = LegacyEnv::from_vars(&get, "ai-ask").unwrap().ctx();
    assert_eq!(ctx.providers_dir, Some(script.join("providers")));
    assert_eq!(ctx.home, d.path());
}

#[test]
fn legacy_env_requires_script_dir() {
    let none = |_: &str| None;
    let err = LegacyEnv::from_vars(&none, "ai-ask").unwrap_err();
    assert_eq!(
        err,
        "ai: legacy:ai-ask must be run through its shim (AI_SCRIPT_DIR unset)"
    );
    let empty = |k: &str| (k == "AI_SCRIPT_DIR").then(OsString::new);
    assert!(
        LegacyEnv::from_vars(&empty, "ai-task")
            .unwrap_err()
            .contains("legacy:ai-task")
    );
}

#[test]
fn legacy_env_missing_home_is_root() {
    let get = |k: &str| (k == "AI_SCRIPT_DIR").then(|| OsString::from("/x"));
    let env = LegacyEnv::from_vars(&get, "ai-ask").unwrap();
    assert_eq!(env.home, Path::new("/"));
}

/// `mktemp`'s directory: `TMPDIR`, else `/tmp` when unset or empty.
#[test]
fn legacy_env_tmp_dir() {
    let env = |tmp: Option<&str>| {
        let tmp = tmp.map(OsString::from);
        let get = move |k: &str| match k {
            "AI_SCRIPT_DIR" => Some(OsString::from("/x")),
            "TMPDIR" => tmp.clone(),
            _ => None,
        };
        LegacyEnv::from_vars(&get, "ai-task").unwrap().tmp_dir()
    };
    assert_eq!(env(None), Path::new("/tmp"));
    assert_eq!(env(Some("")), Path::new("/tmp"));
    assert_eq!(env(Some("/scratch/t")), Path::new("/scratch/t"));
}

#[test]
fn legacy_env_follows_symlinked_shim() {
    let d = tempfile::tempdir().unwrap();
    let d = d.path().canonicalize().unwrap();
    let (real, bin, copy, fake) = (
        d.join("real"),
        d.join("bin"),
        d.join("copy"),
        d.join("fake"),
    );
    for p in [&real, &bin, &copy, &fake] {
        fs::create_dir_all(p).unwrap();
    }
    // The committed shim, so this test cannot drift from it.
    let shim = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../shims/ai-ask"));
    for dir in [&real, &copy] {
        let f = dir.join("ai-ask");
        fs::write(&f, shim).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    }
    symlink(real.join("ai-ask"), bin.join("ai-ask")).unwrap();
    let ai = fake.join("ai");
    fs::write(&ai, "#!/bin/sh\nprintf '%s' \"$AI_SCRIPT_DIR\"\n").unwrap();
    fs::set_permissions(&ai, fs::Permissions::from_mode(0o755)).unwrap();

    let path = format!("{}:/usr/bin:/bin", fake.display());
    let run = |p: &Path| {
        let out = Command::new(p).env("PATH", &path).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(run(&bin.join("ai-ask")), real.display().to_string());
    assert_eq!(run(&copy.join("ai-ask")), copy.display().to_string());
}

#[test]
fn local_time_is_dst_correct() {
    if std::env::var_os("LEGACY_TZ_CHILD").is_some() {
        assert_eq!(local_time(1_782_000_000).offset().local_minus_utc(), 7200);
        assert_eq!(local_time(1_767_225_600).offset().local_minus_utc(), 3600);
        return;
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["local_time_is_dst_correct", "--exact", "--nocapture"])
        .env("TZ", "Europe/Paris")
        .env("LEGACY_TZ_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
}

/// Boot's home: `HOME` only when absolute; unset, empty or relative is none.
#[test]
fn home_from_vars_wants_absolute() {
    let abs = Path::new("/h");
    assert_eq!(
        home_from_vars(&env_from(&[("HOME", abs)])),
        Some(abs.to_path_buf())
    );
    assert_eq!(home_from_vars(&env_from(&[])), None);
    assert_eq!(home_from_vars(&env_from(&[("HOME", Path::new(""))])), None);
    assert_eq!(
        home_from_vars(&env_from(&[("HOME", Path::new("rel"))])),
        None
    );
}
