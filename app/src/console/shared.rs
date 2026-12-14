//! What the `legacy:*` commands share: bash's `${2:?msg}`, the shim's
//! environment, and a refusal printed.

use std::io::{self, Write};

use crate::legacy::LegacyEnv;

/// `${2:?msg}` for the option at `i - 1`: a missing or empty value at `i`
/// stops bash with status 1, printing `<script>: 2: <msg>` (D10).
pub(crate) fn value(
    args: &[String],
    i: usize,
    script: &str,
    msg: &str,
) -> Result<String, (u8, String)> {
    match args.get(i) {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => Err((1, format!("{script}: 2: {msg}\n"))),
    }
}

/// The shim's environment, or its refusal printed (status 1).
pub(crate) fn legacy_env(script: &str) -> Result<LegacyEnv, u8> {
    LegacyEnv::from_process(script).map_err(|msg| {
        let _ = writeln!(io::stderr().lock(), "{msg}");
        1
    })
}

/// A parser's refusal printed on stderr; its status.
pub(crate) fn refuse((status, msg): (u8, String)) -> u8 {
    let _ = io::stderr().lock().write_all(msg.as_bytes());
    status
}
