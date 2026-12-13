//! The legacy environment: what a shim sets up for a `legacy:*` command.

mod env;
pub mod io;

pub use env::{LegacyEnv, NativeEnv, home_from_process, home_from_vars, local_time, now};
