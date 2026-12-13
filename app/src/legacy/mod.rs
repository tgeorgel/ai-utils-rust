//! The legacy environment: what a shim sets up for a `legacy:*` command.

mod env;
pub mod io;

pub use env::{LegacyEnv, local_time, now};
