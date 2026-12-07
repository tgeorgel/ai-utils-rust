//! `ai_core::agents`: the read-only `ai-agent` views, without bash.
#[macro_use]
mod support;

use pretty_assertions::assert_eq;
use support::agents::{
    Mode, cases, charter, default_root, fixture, install_contract, job, modes, routine, rust,
    snapshot, write,
};

/// Every view over every fixture leaves the whole fixture (`tasks/`, the
/// default and configured agents roots, everything else) as it was: names,
/// kinds, bytes, link targets, modes and mtimes.
#[test]
fn views_write_nothing() {
    for case in cases() {
        let (fx, cfg) = fixture(case.config);
        (case.setup)(&fx);
        let before = snapshot(fx.root());
        assert!(
            case.name == "no agents root"
                || before
                    .keys()
                    .any(|p| p.starts_with("app/agents") || p.starts_with("defs")),
            "{}: fixture holds no agents root",
            case.name
        );
        for mode in modes(case.known) {
            rust(&fx, &cfg, mode);
        }
        assert_eq!(snapshot(fx.root()), before, "{}", case.name);
    }
}

/// An explicit `agents_root` that is not a directory warns and lists
/// nothing, even with agents under the default root.
#[test]
fn explicit_root_has_no_fallback() {
    let (fx, cfg) = fixture("agents_root=$HOME/missing/\n");
    charter(&default_root(&fx), "alpha", "act");
    routine(
        &default_root(&fx),
        "alpha",
        "r.md",
        &job("monitor", "daily", "alpha", ""),
    );
    let out = rust(&fx, &cfg, Mode::List);
    assert_eq!(out.stdout, "(no agents defined)\n");
    assert_eq!(
        out.stderr,
        "agents_dir: agents_root is set but '<TREE>/missing' is not a directory\n"
    );
    assert_eq!(out.status, 0);

    let out = rust(&fx, &cfg, Mode::Validate);
    assert_eq!(out.stdout, "(no agents defined)\n");
    assert_eq!(out.status, 0);

    let out = rust(&fx, &cfg, Mode::Publish(Some("r")));
    assert!(
        out.stdout.ends_with("# (no routine with slug 'r')\n"),
        "{}",
        out.stdout
    );
    let out = rust(&fx, &cfg, Mode::Show("r"));
    assert_eq!(out.stdout, "");
    assert!(
        out.stderr.ends_with("ai-agent: no routine with slug 'r'\n"),
        "{}",
        out.stderr
    );
    assert_eq!(out.status, 1);
}

/// The worked example of `agents/CONTRACT.md`, cut out of the reference
/// at test time, validates OK once its placeholder project exists.
#[test]
fn contract_example_validates() {
    let (fx, cfg) = fixture("");
    install_contract(&default_root(&fx));
    write(&fx.tasks().join("projects/some-project.md"), "# p\n");
    let out = rust(&fx, &cfg, Mode::Validate);
    assert_eq!(
        out.stdout,
        "OK: agents/release-hygiene/AGENT.md\nOK: agents/release-hygiene/routines/stale-branches.md\n"
    );
    assert_eq!((out.stderr.as_str(), out.status), ("", 0));

    let out = rust(&fx, &cfg, Mode::List);
    assert_eq!(
        out.stdout,
        "AGENT                ROUTINE                    KIND      SCHEDULE     PERM     STATE\n\
         release-hygiene      stale-branches             monitor   weekly-mon   propose  not published\n"
    );
}

/// The `--validate` substrings each fixture names are in the Rust output
/// (the differential then pins the whole text against bash).
#[test]
fn validate_reports_each_fixture_error() {
    for case in cases() {
        let (fx, cfg) = fixture(case.config);
        (case.setup)(&fx);
        let out = rust(&fx, &cfg, Mode::Validate);
        for want in case.expect {
            assert!(
                out.stdout.contains(want),
                "{}: {want:?} not in\n{}",
                case.name,
                out.stdout
            );
        }
        let failed = out.stdout.contains("ERROR: ");
        assert_eq!(out.status, i32::from(failed), "{}", case.name);
    }
}

/// `printf %-Ns` pads by bytes in the C locale: a two-byte character
/// (7 bytes in a 9-wide column) gets 2 pad spaces, not 3.
#[test]
fn list_pads_by_bytes() {
    let (fx, cfg) = fixture("");
    charter(&default_root(&fx), "alpha", "act");
    routine(
        &default_root(&fx),
        "alpha",
        "r.md",
        &job("modèle", "daily", "alpha", ""),
    );
    let out = rust(&fx, &cfg, Mode::List);
    assert!(
        out.stdout
            .ends_with("alpha                r                          modèle   daily        propose  not published\n"),
        "{}",
        out.stdout
    );
}
