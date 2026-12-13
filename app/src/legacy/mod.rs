//! The legacy environment: what a shim sets up for a `legacy:*` command.

mod env;
pub mod io;

pub(crate) use env::is_executable;
pub use env::{LegacyEnv, NativeEnv, absolute, home_from_process, home_from_vars, local_time, now};
