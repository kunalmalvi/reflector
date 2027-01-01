//! Reflector: a plugin for AI coding harnesses that makes the agent learn from mistakes it repeats
//! within a session. The binary in `main.rs` runs the hooks and the command-line interface.

#[macro_use]
pub mod json;
#[macro_use]
pub mod text;

pub mod analytics;
pub mod cli;
pub mod detect;
pub mod enforce;
pub mod engine;
pub mod harness;
pub mod hooks;
pub mod install;
pub mod intent;
pub mod memory;
pub mod packs;
mod prefilter;
pub mod rules;
pub mod selftest;
pub mod state;
pub mod sync;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
