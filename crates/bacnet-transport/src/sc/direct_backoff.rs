//! The redial backoff of direct dials: how long a URI that failed waits
//! before it is dialled again, and the bounded table of those waits. Split
//! out of `direct_discovery`, which owns the policy's constants.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::direct_discovery::{
    DIRECT_REDIAL_INITIAL_BACKOFF, DIRECT_REDIAL_MAX_BACKOFF, DIRECT_REDIAL_MAX_ENTRIES,
};

/// Backoff delay for `consecutive_failures` (1-indexed) direct failures.
///
/// Exponential `200ms, 400ms, 800ms, ...` capped at 5s. Pure and
/// time-virtualized: tests assert progression without sleeping.
pub(crate) fn redial_backoff_delay(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.saturating_sub(1).min(5);
    DIRECT_REDIAL_INITIAL_BACKOFF
        .saturating_mul(1u32 << shift)
        .min(DIRECT_REDIAL_MAX_BACKOFF)
}

#[derive(Debug, Clone)]
pub(super) struct BackoffEntry {
    pub(super) consecutive_failures: u32,
    pub(super) not_before: Instant,
}

/// Bounded per-URI redial backoff table with FIFO eviction.
///
/// `is_backed_off` is a pure `Instant` comparison (no timers); failures
/// advance the exponential delay, successes remove the entry.
pub(crate) struct RedialBackoff {
    pub(super) entries: HashMap<String, BackoffEntry>,
    order: VecDeque<String>,
}

impl RedialBackoff {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_backed_off(&self, uri: &str, now: Instant) -> bool {
        self.entries
            .get(uri)
            .is_some_and(|entry| now < entry.not_before)
    }

    pub(crate) fn record_failure(&mut self, uri: String, now: Instant) {
        let failures = self
            .entries
            .get(&uri)
            .map(|entry| entry.consecutive_failures.saturating_add(1))
            .unwrap_or(1);
        if !self.entries.contains_key(&uri) {
            self.order.push_back(uri.clone());
        }
        let delay = redial_backoff_delay(failures);
        self.entries.insert(
            uri,
            BackoffEntry {
                consecutive_failures: failures,
                not_before: now + delay,
            },
        );
        while self.entries.len() > DIRECT_REDIAL_MAX_ENTRIES {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.entries.remove(&oldest);
                }
                None => break,
            }
        }
    }

    /// Count `uri`'s current delay again from `now`, with no failure
    /// added: for a failure recorded before a goodbye that outlasted the
    /// delay (#2852). Never shortens a delay; an unknown URI is left alone.
    pub(crate) fn restart_delay(&mut self, uri: &str, now: Instant) {
        if let Some(entry) = self.entries.get_mut(uri) {
            let restarted = now + redial_backoff_delay(entry.consecutive_failures);
            entry.not_before = entry.not_before.max(restarted);
        }
    }

    pub(crate) fn record_success(&mut self, uri: &str) {
        if self.entries.remove(uri).is_some() {
            self.order.retain(|existing| existing != uri);
        }
    }
}
