//! Token-bucket rate limiting keyed by IP or username. Time is passed in,
//! so limits are tested without waiting.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

/// A rate of `per_minute` with bursts of up to `burst`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rate {
    /// Sustained events per minute.
    pub per_minute: f64,
    /// Bucket size.
    pub burst: f64,
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: DateTime<Utc>,
}

/// Buckets per key.
#[derive(Debug)]
pub struct Limiter {
    rate: Rate,
    buckets: HashMap<String, Bucket>,
}

impl Limiter {
    /// Limiter applying `rate` to every key.
    pub fn new(rate: Rate) -> Self {
        Self {
            rate,
            buckets: HashMap::new(),
        }
    }

    fn refill(&mut self, key: &str, now: DateTime<Utc>) -> &mut Bucket {
        let rate = self.rate;
        let bucket = self.buckets.entry(key.to_owned()).or_insert(Bucket {
            tokens: rate.burst,
            at: now,
        });
        let secs = (now - bucket.at).num_milliseconds().max(0) as f64 / 1000.0;
        bucket.tokens = (bucket.tokens + secs * rate.per_minute / 60.0).min(rate.burst);
        bucket.at = now;
        bucket
    }

    /// Seconds until one event is allowed again, or 0 if it is allowed now.
    fn wait(&self, tokens: f64) -> u64 {
        if tokens >= 1.0 {
            0
        } else {
            ((1.0 - tokens) * 60.0 / self.rate.per_minute)
                .ceil()
                .max(1.0) as u64
        }
    }

    /// Takes one event. `Err(retry_after_secs)` when over the limit.
    pub fn take(&mut self, key: &str, now: DateTime<Utc>) -> Result<(), u64> {
        self.take_n(key, 1.0, now)
    }

    /// Takes `n` events at once, or none. `Err(retry_after_secs)` when the
    /// bucket holds fewer.
    pub fn take_n(&mut self, key: &str, n: f64, now: DateTime<Utc>) -> Result<(), u64> {
        let tokens = self.refill(key, now).tokens;
        if tokens < n {
            return Err(self.wait(tokens - n + 1.0));
        }
        self.refill(key, now).tokens -= n;
        Ok(())
    }

    /// Drops buckets untouched since `before`, so memory follows active keys.
    /// Use a horizon long enough for a bucket to refill completely.
    pub fn forget_idle(&mut self, before: DateTime<Utc>) {
        self.buckets.retain(|_, b| b.at > before);
    }

    /// Checks without taking: `Err(retry_after_secs)` when exhausted.
    pub fn check(&mut self, key: &str, now: DateTime<Utc>) -> Result<(), u64> {
        let tokens = self.refill(key, now).tokens;
        if tokens < 1.0 {
            Err(self.wait(tokens))
        } else {
            Ok(())
        }
    }

    /// Takes one event even if exhausted (records a failure).
    pub fn record(&mut self, key: &str, now: DateTime<Utc>) {
        let bucket = self.refill(key, now);
        bucket.tokens = (bucket.tokens - 1.0).max(0.0);
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    fn at(ms: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::milliseconds(ms)
    }

    #[test]
    fn burst_then_steady_rate() {
        let mut l = Limiter::new(Rate {
            per_minute: 10.0,
            burst: 5.0,
        });
        for _ in 0..5 {
            assert!(l.take("ip", at(0)).is_ok());
        }
        assert_eq!(l.take("ip", at(0)), Err(6), "one token every 6 s");
        assert!(l.take("other", at(0)).is_ok(), "keys are independent");
        assert!(l.take("ip", at(6_000)).is_ok());
        assert!(l.take("ip", at(6_000)).is_err());
    }

    #[test]
    fn check_does_not_consume_and_record_does() {
        let mut l = Limiter::new(Rate {
            per_minute: 20.0,
            burst: 2.0,
        });
        assert!(l.check("u", at(0)).is_ok());
        assert!(l.check("u", at(0)).is_ok());
        l.record("u", at(0));
        l.record("u", at(0));
        l.record("u", at(0));
        assert!(l.check("u", at(0)).is_err());
        assert!(l.check("u", at(3_000)).is_ok(), "recovers after the window");
    }
}
