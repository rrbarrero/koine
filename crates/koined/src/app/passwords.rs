//! Argon2id for administrator passwords, with bounded concurrency and a
//! bounded wait queue so a login flood cannot exhaust memory or CPU.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use tokio::sync::Semaphore;

/// Argon2id and pool settings.
#[derive(Debug, Clone, Copy)]
pub struct PoolConfig {
    /// Memory per hash in KiB.
    pub m_cost_kib: u32,
    /// Iterations.
    pub t_cost: u32,
    /// Lanes.
    pub p_cost: u32,
    /// Hashes running at once.
    pub max_inflight: usize,
    /// Requests allowed to wait for a slot.
    pub queue_cap: usize,
    /// Longest wait for a slot.
    pub queue_timeout: Duration,
}

impl PoolConfig {
    /// `clamp(min(cpus, budget / m_cost), 1, 16)`.
    pub fn max_inflight_for(cpus: usize, memory_budget_mib: u32, m_cost_kib: u32) -> usize {
        let by_memory = (memory_budget_mib * 1024 / m_cost_kib.max(1)) as usize;
        cpus.min(by_memory).clamp(1, 16)
    }
}

impl Default for PoolConfig {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        Self {
            m_cost_kib: 19_456,
            t_cost: 2,
            p_cost: 1,
            max_inflight: Self::max_inflight_for(cpus, 64, 19_456),
            queue_cap: 32,
            queue_timeout: Duration::from_millis(2000),
        }
    }
}

/// No hashing slot became free in time, or the queue is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("too many password checks in progress")]
pub struct Busy;

/// Bounded Argon2id worker pool.
pub struct PasswordPool {
    config: PoolConfig,
    slots: Arc<Semaphore>,
    waiting: AtomicUsize,
    running: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    verifications: Arc<AtomicUsize>,
}

impl PasswordPool {
    /// Pool with `config`.
    pub fn new(config: PoolConfig) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(config.max_inflight)),
            config,
            waiting: AtomicUsize::new(0),
            running: Arc::default(),
            peak: Arc::default(),
            verifications: Arc::default(),
        }
    }

    fn argon2(config: PoolConfig) -> Argon2<'static> {
        let params = Params::new(config.m_cost_kib, config.t_cost, config.p_cost, None)
            .expect("valid Argon2 parameters");
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
    }

    /// Hashes `password` (PHC string). Blocking: use at startup only.
    pub fn hash_blocking(&self, password: &str) -> String {
        Self::argon2(self.config)
            .hash_password(password.as_bytes())
            .expect("Argon2 hashing")
            .to_string()
    }

    /// How many verifications actually ran Argon2id.
    pub fn verifications(&self) -> usize {
        self.verifications.load(Ordering::SeqCst)
    }

    /// Most hashes ever observed running at once.
    pub fn peak_inflight(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    /// Checks `password` against `phc`, waiting for a slot at most
    /// `queue_timeout`.
    pub async fn verify(&self, phc: String, password: String) -> Result<bool, Busy> {
        if self.waiting.fetch_add(1, Ordering::SeqCst) >= self.config.queue_cap {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            return Err(Busy);
        }
        let permit = tokio::time::timeout(
            self.config.queue_timeout,
            self.slots.clone().acquire_owned(),
        )
        .await;
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        let Ok(Ok(permit)) = permit else {
            return Err(Busy);
        };
        let (config, running, peak) = (self.config, self.running.clone(), self.peak.clone());
        self.verifications.fetch_add(1, Ordering::SeqCst);
        tokio::task::spawn_blocking(move || {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            let ok = PasswordHash::new(&phc).is_ok_and(|h| {
                Self::argon2(config)
                    .verify_password(password.as_bytes(), &h)
                    .is_ok()
            });
            running.fetch_sub(1, Ordering::SeqCst);
            drop(permit);
            ok
        })
        .await
        .map_err(|_| Busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cheap(max_inflight: usize, queue_cap: usize) -> PoolConfig {
        PoolConfig {
            m_cost_kib: 8 * 1024,
            t_cost: 1,
            p_cost: 1,
            max_inflight,
            queue_cap,
            queue_timeout: Duration::from_secs(10),
        }
    }

    #[test]
    fn concurrency_follows_memory_and_cpu() {
        assert_eq!(PoolConfig::max_inflight_for(8, 64, 19_456), 3);
        assert_eq!(PoolConfig::max_inflight_for(2, 64, 19_456), 2);
        assert_eq!(PoolConfig::max_inflight_for(64, 4096, 1024), 16);
        assert_eq!(PoolConfig::max_inflight_for(8, 1, 19_456), 1);
    }

    #[tokio::test]
    async fn verifies_and_rejects() {
        let pool = PasswordPool::new(cheap(2, 4));
        let phc = pool.hash_blocking("right");
        assert!(phc.starts_with("$argon2id$"));
        assert_eq!(pool.verify(phc.clone(), "right".into()).await, Ok(true));
        assert_eq!(pool.verify(phc, "wrong".into()).await, Ok(false));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn bounded_inflight_and_queue_fail_fast() {
        let pool = Arc::new(PasswordPool::new(cheap(2, 3)));
        let phc = pool.hash_blocking("pw");
        let total = 2 + 3 + 6;
        let tasks: Vec<_> = (0..total)
            .map(|_| {
                let (pool, phc) = (pool.clone(), phc.clone());
                tokio::spawn(async move { pool.verify(phc, "pw".into()).await })
            })
            .collect();
        let mut ok = 0;
        let mut busy = 0;
        for t in tasks {
            match t.await.unwrap() {
                Ok(true) => ok += 1,
                Err(Busy) => busy += 1,
                Ok(false) => panic!("wrong result"),
            }
        }
        assert!(pool.peak_inflight() <= 2, "peak {}", pool.peak_inflight());
        assert!(busy >= 1, "requests beyond inflight + queue must fail fast");
        assert!(ok >= 2, "{ok} ok, {busy} busy");
    }
}
