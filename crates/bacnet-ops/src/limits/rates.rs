//! What the request rates remember: when the last request went, what units
//! owe to the others, and the meter. Who goes at a place is the
//! [`queue`](super::queue)'s to choose.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use tokio::time::Instant;

use super::METER_WINDOW;
use super::path::Rank;
use super::renewals::Renewals;

/// The spacing of `per_second` requests a second; zero for 0 (no cap).
pub(super) fn spacing(per_second: u32) -> Duration {
    match per_second {
        0 => Duration::ZERO,
        n => Duration::from_secs(1) / n,
    }
}

/// An [`Overlay`](super::Overlay) in force.
pub(super) struct Layer {
    pub(super) interval: Duration,
    pub(super) networks: Networks,
}

/// The rate of each network: requests to it are spaced as the global cap
/// spaces all of them.
pub(super) struct Networks {
    /// The spacing of a network without a rate of its own; zero for none.
    default: Duration,
    rates: HashMap<u16, Duration>,
}

impl Networks {
    pub(super) fn new(default: u32, rates: impl IntoIterator<Item = (u16, u32)>) -> Self {
        Self {
            default: spacing(default),
            rates: rates
                .into_iter()
                .map(|(network, per_second)| (network, spacing(per_second)))
                .collect(),
        }
    }

    /// The spacing of requests to `network`; zero for none.
    fn interval(&self, network: u16) -> Duration {
        self.rates.get(&network).copied().unwrap_or(self.default)
    }

    /// These rates joined with `other`'s: each network at the stricter.
    pub(super) fn join(&self, other: &Self) -> Self {
        let networks = self.rates.keys().chain(other.rates.keys());
        Self {
            default: self.default.max(other.default),
            rates: networks
                .map(|&n| (n, self.interval(n).max(other.interval(n))))
                .collect(),
        }
    }
}

/// The spacings: the limits' own, and an overlay's while one is in force.
pub(super) struct Spacings {
    pub(super) global: Duration,
    pub(super) networks: Option<Networks>,
    pub(super) layer: Option<Layer>,
}

impl Spacings {
    /// The global one in force, the stricter of the two; zero for none.
    pub(super) fn all(&self) -> Duration {
        let layer = self.layer.as_ref();
        layer.map_or(self.global, |layer| layer.interval.max(self.global))
    }

    /// That of `network` in force; zero for none.
    pub(super) fn of(&self, network: Option<u16>) -> Duration {
        let layer = self.layer.as_ref().map(|layer| &layer.networks);
        let networks = layer.or(self.networks.as_ref());
        networks
            .zip(network)
            .map_or(Duration::ZERO, |(networks, n)| networks.interval(n))
    }

    /// True when requests are spaced per network too.
    pub(super) fn paces_networks(&self) -> bool {
        self.networks.is_some() || self.layer.is_some()
    }
}

/// One rate. A place comes a spacing after the last request went, so it is an
/// upper limit: a request that goes a little late for its place moves the
/// next one.
#[derive(Default)]
pub(super) struct Rate {
    /// The spacing in force; zero for none.
    pub(super) interval: Duration,
    /// When the last request went. Kept without a spacing too: one that
    /// comes into force counts from it.
    last: Option<Instant>,
    /// The places that units owe to the others: those they took while another
    /// could have gone, less those that others took since. The places of a
    /// unit aren't added to what was owed as it began; the larger of the two
    /// is owed. A new unit begins though places are owed where no other can
    /// go at that moment, as behind a router whose path is busy. Added up,
    /// ten minutes of local units made the next unit behind that router wait
    /// for ten more.
    pub(super) owed: u32,
    /// The same, of the places taken since the last unit began.
    since: u32,
    /// How many places units took in a row while another could have gone. A
    /// renewal's between them doesn't count, here or for what is owed.
    pub(super) row: u32,
    /// One that is no unit's went since the last place of a unit.
    pub(super) between: bool,
    /// The renewals that went in a row.
    pub(super) renewals: Renewals,
}

/// Who could have gone in the place that another takes.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Could {
    pub(super) renewal: bool,
    /// One that is no renewal and no unit's.
    pub(super) other: bool,
}

impl Rate {
    /// One spaced by `interval`, at which nothing went yet.
    pub(super) fn spaced(interval: Duration) -> Self {
        Self {
            interval,
            ..Self::default()
        }
    }

    /// When the next place comes; `None` for one that is there in any case.
    pub(super) fn due(&self) -> Option<Instant> {
        let last = self.last.filter(|_| !self.interval.is_zero())?;
        Some(last + self.interval)
    }

    /// Nothing is owed any more.
    pub(super) fn settle(&mut self) {
        self.forgive();
        self.row = 0;
    }

    /// Nothing is owed any more, but the row of units goes on.
    pub(super) fn forgive(&mut self) {
        self.owed = 0;
        self.since = 0;
    }

    /// A request of `rank` takes its place `now`, while others that are no
    /// unit's `could` have gone, or one at least `waits` for something. If it
    /// is `given` the turn of a renewal or a unit, the renewals' row stays as
    /// it is: it was no turn of the others'.
    pub(super) fn takes(
        &mut self,
        now: Instant,
        rank: Rank,
        could: Could,
        waits: bool,
        given: bool,
    ) {
        self.last = Some(now);
        if !given {
            self.renewals.went(rank, could.other);
        }
        self.between = !rank.is_units();
        if rank == Rank::First {
            self.since = 0;
        }
        if self.interval.is_zero() {
            self.settle();
        } else if rank.is_renewal() {
            // Its place counts for nobody: what was next is next after it.
        } else if !rank.is_units() {
            self.owed = self.owed.saturating_sub(1);
            self.since = self.since.saturating_sub(1);
            self.row = 0;
        } else if could.renewal || could.other {
            self.since = self.since.saturating_add(1);
            self.owed = self.owed.max(self.since);
            self.row = self.row.saturating_add(1);
        } else if !waits {
            self.settle();
        }
    }
}

/// The requests that went within the meter's window, oldest first, each
/// marked when an agent's account was charged for it.
#[derive(Default)]
pub(super) struct Meter(VecDeque<(Instant, bool)>);

impl Meter {
    pub(super) fn went(&mut self, now: Instant, agent: bool) {
        let old = |went: &(Instant, bool)| now.saturating_duration_since(went.0) >= METER_WINDOW;
        while self.0.front().is_some_and(old) {
            self.0.pop_front();
        }
        self.0.push_back((now, agent));
    }

    /// The requests of the window up to `now` that are `which`.
    pub(super) fn count(&self, now: Instant, which: impl Fn(bool) -> bool) -> usize {
        let within = |at: Instant| now.saturating_duration_since(at) < METER_WINDOW;
        let went = self.0.iter();
        went.filter(|&&(at, agent)| within(at) && which(agent))
            .count()
    }
}
