//! When the first renewals of the hubs' subscriptions go (#3241).
//!
//! Subscriptions that start together, as all of a host's do when it starts or
//! as an outage ends, would be due together in each lifetime, more at once than
//! the rate carries within the margin. So each has its first renewal at a time
//! of its own between its start and when it would be due, and as each later one
//! goes the same time after the last, they stay apart. All that share the
//! limits share the rate, and so the counter that those times come from.
//!
//! It is a counter and no chance, so that a run can be repeated: the fractions
//! of the multiples of the golden ratio spread evenly however many there are,
//! and any few in a row, which one device's mostly are, are far apart.

#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::RequestLimits;

/// The golden ratio's fraction, in units of 2^-64.
const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

/// Counts the subscriptions that were started.
#[derive(Default)]
pub(super) struct Spread {
    started: AtomicU64,
    /// No renewal has a time of its own.
    #[cfg(test)]
    off: AtomicBool,
}

impl Spread {
    /// The next one's part of `whole`.
    fn next(&self, whole: Duration) -> Duration {
        #[cfg(test)]
        if self.off.load(Ordering::Relaxed) {
            return whole;
        }
        let nth = self.started.fetch_add(1, Ordering::Relaxed);
        let nth = nth.wrapping_add(1);
        // Wraps at each whole one, which leaves the fraction.
        let part = u128::from(nth.wrapping_mul(GOLDEN));
        let nanos = (whole.as_nanos().min(u128::from(u64::MAX)) * part) >> 64;
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
}

impl RequestLimits {
    /// How long after its start a hub's new subscription is renewed first: at
    /// `latest` when it is due without a time of its own, and no sooner than
    /// `soonest`, unless it is due before.
    pub(crate) fn first_renewal(&self, soonest: Duration, latest: Duration) -> Duration {
        self.spread.next(latest).max(soonest).min(latest)
    }

    /// From here on each first renewal goes when its lifetime says, for a test
    /// that needs one at a time it knows, or several at once.
    #[cfg(test)]
    pub(crate) fn renew_together(&self) {
        self.spread.off.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    /// However many there are, no gap between two of them is over two and a
    /// half times what it is on average, and any two in a row are far apart.
    #[test]
    fn first_renewals_are_spread_evenly() {
        for count in [2, 10, 16, 480, 1_000, 1_600] {
            let limits = RequestLimits::new(10);
            let whole = secs(240);
            let times: Vec<_> = (0..count)
                .map(|_| limits.first_renewal(Duration::ZERO, whole))
                .collect();
            for two in times.windows(2) {
                assert!(two[0].abs_diff(two[1]) > whole / 3, "{two:?}");
            }
            let mut times = times;
            times.push(whole);
            times.sort_unstable();
            let mut last = Duration::ZERO;
            for time in times {
                assert!((time - last) * count * 2 < whole * 5, "{count}: {time:?}");
                last = time;
            }
        }
    }

    #[test]
    fn a_first_renewal_is_neither_too_soon_nor_later_than_it_was() {
        let limits = RequestLimits::new(0);
        for _ in 0..1_000 {
            let at = limits.first_renewal(secs(12), secs(240));
            assert!((secs(12)..=secs(240)).contains(&at), "{at:?}");
            // Of a lifetime shorter than two timeouts.
            assert_eq!(limits.first_renewal(secs(12), secs(5)), secs(5));
        }
    }
}
