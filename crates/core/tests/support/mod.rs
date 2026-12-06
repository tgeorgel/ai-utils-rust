//! Shared test support. Included by each integration test with `mod support;`.
#![allow(dead_code, unused_macros, unused_imports)]

/// Early-returns from the enclosing test, printing a skip line to stderr,
/// when differential tests against the bash reference are disabled.
macro_rules! bashref_test {
    () => {
        if !$crate::support::bashref::enabled() {
            eprintln!("skipped: AIU_BASHREF unset");
            return;
        }
    };
}

pub mod bashref;
