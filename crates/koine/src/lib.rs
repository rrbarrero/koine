//! `koine`: MCP bridge between a coding-agent session and the koine bus.
//!
//! Layout (hexagonal): [`ports`] defines what the core needs, [`app`] holds
//! the use cases, [`adapters`] implement the ports, and `main.rs` wires them.

pub mod adapters;
pub mod app;
pub mod cli;
pub mod config;
pub mod ports;

#[cfg(test)]
pub(crate) mod testing;
