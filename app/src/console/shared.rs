//! What the console commands share: bash's `${2:?msg}`, the shim's
//! environment, a refusal printed, and the native agent commands' context.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;

use ai_core::ctx::Ctx;

use crate::env::NativeEnv;
use crate::legacy::LegacyEnv;

/// `${2:?msg}` for the option at `i - 1`: a missing or empty value at `i`
/// stops bash with status 1, printing `<script>: 2: <msg>` (D10).
pub(crate) fn value<T: Clone + AsRef<OsStr>>(
    args: &[T],
    i: usize,
    script: &str,
    msg: &str,
) -> Result<T, (u8, String)> {
    match args.get(i) {
        Some(v) if !v.as_ref().is_empty() => Ok(v.clone()),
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

/// A native `agent:*` or `agent:ask` command's context, the config loaded
/// once (its warnings printed once), or D7's refusal printed (status 1): a
/// relative `agents_root` (the binary does not depend on its cwd). An
/// empty value is unset.
pub(crate) fn native_agents_ctx(env: &NativeEnv) -> Result<Ctx, u8> {
    let ctx = env.ctx();
    match ctx.cfg.get("agents_root").filter(|v| !v.is_empty()) {
        Some(root) if !Path::new(root).is_absolute() => {
            let _ = writeln!(
                io::stderr().lock(),
                "agents_root must be an absolute path: {root}"
            );
            Err(1)
        }
        _ => Ok(ctx),
    }
}
