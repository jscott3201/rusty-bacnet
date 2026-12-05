use super::{BipServerBuilder, ServerBuilder, TransportPort, runtime_clock};
use bacnet_types::error::Error;
use bacnet_types::sync::MutexExt;
use std::sync::Mutex;
use std::time::Instant;

/// Optional global authorization budget for DISABLE_INITIATION, not ingress protection.
/// Use `Some(Default::default())` to enable; server configuration defaults to None.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DccDisableRateLimit {
    /// Initial and maximum whole tokens (1..=65535).
    pub capacity: u32,
    /// Time to earn one token, in milliseconds (1..=86400000).
    pub refill_interval_ms: u64,
}

impl Default for DccDisableRateLimit {
    fn default() -> Self {
        Self {
            capacity: 3,
            refill_interval_ms: 20_000,
        }
    }
}

impl DccDisableRateLimit {
    /// Validate local operator limits before startup/dialing, without time arithmetic.
    pub fn validate(self) -> Result<(), Error> {
        if !(1..=65535).contains(&self.capacity)
            || !(1..=86_400_000).contains(&self.refill_interval_ms)
        {
            return Err(Error::invalid_config(
                "DCC disable rate requires capacity 1..=65535 and refill_interval_ms 1..=86400000",
            ));
        }
        Ok(())
    }
}

/// A token bucket's fixed part: what one token costs, in nanoseconds of
/// refill time, and the most credit it holds. Shared by the DISABLE_INITIATION
/// budget and the password throttle (#2915).
#[derive(Clone, Copy)]
pub(super) struct Rate {
    interval_ns: u128,
    maximum: u128,
}

impl Rate {
    /// `capacity` tokens, one earned back every `refill_interval_ms`. Both
    /// are validated settings, so neither is zero.
    pub(super) fn new(capacity: u32, refill_interval_ms: u64) -> Self {
        let interval_ns = u128::from(refill_interval_ms) * 1_000_000;
        Self {
            interval_ns,
            maximum: interval_ns * u128::from(capacity),
        }
    }

    /// A full bucket as of `now`.
    pub(super) fn full(self, now: Instant) -> Credit {
        Credit {
            credit: self.maximum,
            last: now,
        }
    }
}

/// A token bucket's changing part. Its owner keeps it under a lock and
/// reads `now` under that lock, so concurrent callers cannot move `last`
/// backwards.
pub(super) struct Credit {
    // Credit is measured in nanoseconds: one token costs interval_ns. This
    // retains fractional progress even across denied checks, without floats.
    credit: u128,
    last: Instant,
}

impl Credit {
    /// Whether a whole token is there at `now`, after adding what the time
    /// since the last look earned. Spends nothing.
    pub(super) fn has_token(&mut self, rate: Rate, now: Instant) -> bool {
        self.credit = self
            .credit
            .saturating_add(now.saturating_duration_since(self.last).as_nanos())
            .min(rate.maximum);
        self.last = now;
        self.credit >= rate.interval_ns
    }

    /// Spend one token, which [`Self::has_token`] found.
    pub(super) fn spend(&mut self, rate: Rate) {
        self.credit = self.credit.saturating_sub(rate.interval_ns);
    }
}

pub(super) struct Bucket {
    rate: Rate,
    state: Mutex<Credit>,
}

impl Bucket {
    pub(super) fn new(config: DccDisableRateLimit) -> Result<Self, Error> {
        config.validate()?;
        let rate = Rate::new(config.capacity, config.refill_interval_ms);
        Ok(Self {
            rate,
            state: Mutex::new(rate.full(runtime_clock::now())),
        })
    }

    pub(super) fn admit(&self) -> bool {
        let mut state = self.state.locked();
        // Read time under the lock: concurrent callers cannot move last backwards.
        let now = runtime_clock::now();
        if !state.has_token(self.rate, now) {
            return false;
        }
        state.spend(self.rate);
        // Admission is charged now, with no rollback on later cancellation.
        true
    }
}

impl<T: TransportPort + 'static> ServerBuilder<T> {
    /// Limit authorized DISABLE_INITIATION globally; None (default) disables it.
    /// ENABLE is exempt. Each new native server starts with a full bucket.
    pub fn dcc_disable_rate_limit(mut self, limit: Option<DccDisableRateLimit>) -> Self {
        self.config.dcc_disable_rate_limit = limit;
        self
    }
}

impl BipServerBuilder {
    /// Limit authorized DISABLE_INITIATION globally; None (default) disables it.
    pub fn dcc_disable_rate_limit(mut self, limit: Option<DccDisableRateLimit>) -> Self {
        self.config.dcc_disable_rate_limit = limit;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use tokio::time::{Duration, advance};

    #[tokio::test(start_paused = true)]
    async fn dcc_disable_rate_fractional_boundaries_and_idle_cap() {
        let bucket = Bucket::new(DccDisableRateLimit::default()).unwrap();
        for _ in 0..3 {
            assert!(bucket.admit());
        }
        assert!(!bucket.admit());
        // Repeated denials must preserve all accumulated fractional credit.
        for _ in 0..19 {
            advance(Duration::from_secs(1)).await;
            assert!(!bucket.admit());
        }
        advance(Duration::from_millis(999)).await;
        assert!(!bucket.admit());
        advance(Duration::from_micros(999)).await;
        assert!(!bucket.admit());
        advance(Duration::from_micros(1)).await;
        assert!(bucket.admit());
        assert!(!bucket.admit());
        advance(Duration::from_millis(45_500)).await;
        assert!(bucket.admit());
        assert!(bucket.admit());
        assert!(!bucket.admit());
        advance(Duration::from_millis(14_500)).await;
        assert!(bucket.admit());
        assert!(!bucket.admit());
        advance(Duration::from_secs(86400 * 365)).await;
        for _ in 0..3 {
            assert!(bucket.admit());
        }
        assert!(!bucket.admit());
    }

    #[test]
    fn dcc_disable_rate_concurrent_global_burst() {
        let bucket = Arc::new(
            Bucket::new(DccDisableRateLimit {
                capacity: 3,
                refill_interval_ms: 86_400_000,
            })
            .unwrap(),
        );
        let barrier = Arc::new(Barrier::new(32));
        let threads: Vec<_> = (0..32)
            .map(|_| {
                let bucket = bucket.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    bucket.admit()
                })
            })
            .collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|t| usize::from(t.join().unwrap()))
                .sum::<usize>(),
            3
        );
        assert!(!bucket.admit());
    }
}
