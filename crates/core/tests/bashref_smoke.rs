#[macro_use]
mod support;

#[test]
fn task_slug_from_name_roundtrip() {
    bashref_test!();
    let out = support::bashref::call("task_slug_from_name", &["2026-08-13_c1-ch01.md"], &[]);
    assert_eq!(out.stdout, "c1-ch01\n");
    assert_eq!(out.status, 0);
}
