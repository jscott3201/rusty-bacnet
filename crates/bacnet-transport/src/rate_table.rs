//! A bounded table of token buckets, one per source, generic over the
//! bucket's arithmetic.
//!
//! Two limits use it: the BACnet/SC control-message limit (#518), whose
//! [`ControlRate`](crate::sc::control_rate::ControlRate) counts `f64`
//! tokens, and the BACnet/SC hub's per-certificate broadcast budget (#2900),
//! which counts integer nanotokens. Both get the same bound and eviction
//! from here.
//!
//! Bounds: at most `capacity` buckets, set when the table is made:
//! [`RATE_TABLE_SOURCES`] for an SC NPDU queue, and at least as many as the
//! hub admits clients for a hub's tables. When the table is full, buckets
//! that have refilled completely are dropped first (losing nothing, as a new
//! bucket starts full). If none has, a new source shares one overflow
//! bucket, so sources already tracked keep their own budgets however many
//! new sources appear. The price: a sender holding every bucket drained
//! (that many VMACs or certificates, each flooding) leaves every new source
//! only the shared overflow budget until some bucket refills.

use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;

use tokio::time::Instant;

/// Most sources with a bucket of their own in the table of one SC NPDU
/// queue, and the fewest in a hub's.
pub(crate) const RATE_TABLE_SOURCES: usize = 256;

/// One source's token bucket, refilled continuously up to its burst.
pub(crate) trait TokenBucket {
    /// The burst and refill rate every bucket of one table shares.
    type Limit: Copy + Debug;

    /// A bucket holding its whole burst at `now`.
    fn full(limit: Self::Limit, now: Instant) -> Self;

    /// Refill up to `now`, then spend one token if the bucket holds one.
    fn take(&mut self, limit: Self::Limit, now: Instant) -> bool;

    /// Whether the bucket would hold its whole burst at `now`, without
    /// changing it: such a bucket can be dropped, as a new one starts full.
    fn is_full(&self, limit: Self::Limit, now: Instant) -> bool;
}

/// The buckets of one limit, by source.
#[derive(Debug)]
pub(crate) struct RateTable<K, B: TokenBucket> {
    limit: B::Limit,
    capacity: usize,
    sources: HashMap<K, B>,
    overflow: Option<B>,
}

impl<K: Eq + Hash, B: TokenBucket> RateTable<K, B> {
    /// An empty table of at most `capacity` sources, whose buckets all
    /// follow `limit`.
    pub(crate) fn new(limit: B::Limit, capacity: usize) -> Self {
        Self {
            limit,
            capacity,
            sources: HashMap::new(),
            overflow: None,
        }
    }

    /// Whether `key` may spend one more token now, charging its bucket if
    /// so.
    pub(crate) fn admit(&mut self, key: K, now: Instant) -> bool {
        let limit = self.limit;
        if let Some(bucket) = self.sources.get_mut(&key) {
            return bucket.take(limit, now);
        }
        if self.sources.len() >= self.capacity {
            self.sources.retain(|_, bucket| !bucket.is_full(limit, now));
        }
        if self.sources.len() < self.capacity {
            let mut bucket = B::full(limit, now);
            let admitted = bucket.take(limit, now);
            self.sources.insert(key, bucket);
            return admitted;
        }
        self.overflow
            .get_or_insert_with(|| B::full(limit, now))
            .take(limit, now)
    }

    #[cfg(test)]
    pub(crate) fn tracked(&self) -> usize {
        self.sources.len()
    }

    // Its one caller is the SC hub's control-rate table.
    #[cfg(all(test, feature = "sc-tls"))]
    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }
}
