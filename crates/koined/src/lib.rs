//! `koined`: control plane of the koine bus.
//!
//! Layout (hexagonal): [`domain`] is pure, [`app`] holds the use cases over
//! [`ports`], and [`adapters`] implement the ports (SQLite, MQTT) and expose
//! the use cases (HTTP). `main.rs` wires them.

pub mod adapters;
pub mod app;
pub mod config;
pub mod domain;
pub mod ports;

#[cfg(test)]
pub(crate) mod testing;
