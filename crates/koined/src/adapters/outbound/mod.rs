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
