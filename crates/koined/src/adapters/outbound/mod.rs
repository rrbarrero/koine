//! Outbound adapters: storage, broker control, clock and randomness.

pub mod mqtt;
pub mod rustfs;
pub mod sqlite;
mod sqlite_approvals;
mod sqlite_events;
mod sqlite_host_labels;
mod sqlite_reserves;
mod sqlite_tasks;

use chrono::{DateTime, Utc};

use crate::ports::{Clock, Random};

/// Installs `ring` as the process-wide rustls provider. Idempotent.
///
/// koined speaks plain HTTP, but a build together with `koine` (one cargo
/// invocation, as the release does) unifies reqwest's features and turns on
/// `rustls-no-provider`: reqwest then panics when it builds a client unless
/// a provider is installed first.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// The system clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// The operating system's random source.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsRandom;

impl Random for OsRandom {
    fn fill(&self, buf: &mut [u8]) {
        getrandom::fill(buf).expect("the OS random source is available");
    }
}
