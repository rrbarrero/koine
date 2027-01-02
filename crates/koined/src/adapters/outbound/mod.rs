//! Outbound adapters: storage, broker control, notifications, clock and
//! randomness.

pub mod fcm;
pub mod mqtt;
pub mod rustfs;
pub mod sqlite;
mod sqlite_allow_rules;
mod sqlite_approvals;
mod sqlite_chats;
mod sqlite_confirmations;
mod sqlite_devices;
mod sqlite_events;
mod sqlite_favorites;
mod sqlite_host_labels;
mod sqlite_norms;
mod sqlite_pictures;
mod sqlite_proposals;
mod sqlite_reserves;
mod sqlite_sessions;
mod sqlite_stopped;
mod sqlite_tasks;

use chrono::{DateTime, Utc};

use crate::ports::{Clock, Random};

/// Installs `ring` as the process-wide rustls provider. Idempotent.
///
/// reqwest has no provider of its own (`rustls-no-provider`): it panics when
/// it builds a client, even one that only speaks plain HTTP, unless one is
/// installed first.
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
