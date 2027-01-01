//! Dates for the records a BACnet/SC link and hub keep for a Network Port
//! (#2852).
//!
//! Neither has a wall clock. A device lends one ([`Dater::lend`]) and each
//! event is dated once, when it happens. An event there is no date for,
//! from before any clock or under one that had none to give, keeps its
//! monotonic instant and is dated from its age by the next clock lent that
//! has a date. Until then its date and time read unspecified.
//!
//! **Locks.** The clock sits behind a leaf mutex of its own, held while an
//! event is recorded: an event is dated by the clock or kept for it, never
//! neither. The records' own mutex is taken after it, or alone.

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use bacnet_types::constructed::UNSPECIFIED_DATE_TIME;
use bacnet_types::primitives::{Date, Time};
use bacnet_types::sc_port::ScPortClock;
use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

/// When something happened, as far as its recorder can say yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stamp {
    /// It hasn't.
    Never,
    /// With no clock lent, or under one that had no date to give: dated
    /// from its age by the next clock lent that has one.
    Undated(Instant),
    /// Dated by the clock.
    Dated((Date, Time)),
}

impl Stamp {
    /// The date and time a row shows: unspecified until the clock gave one.
    pub(crate) fn shown(self) -> (Date, Time) {
        match self {
            Self::Dated(when) => when,
            Self::Never | Self::Undated(_) => UNSPECIFIED_DATE_TIME,
        }
    }
}

/// The device's clock, once lent, and the rule for dating events with it.
pub(crate) struct Dater {
    clock: StdMutex<Option<ScPortClock>>,
}

impl Dater {
    pub(crate) const fn new() -> Self {
        Self {
            clock: StdMutex::new(None),
        }
    }

    /// Record one event: `change` gets the event's stamp, read from the
    /// clock, and runs with the clock still held, so a clock lent meanwhile
    /// waits and then finds the event. With no clock, or one that has no
    /// date now, the event keeps its instant for a later clock to date.
    pub(crate) fn record<R>(&self, change: impl FnOnce(Stamp) -> R) -> R {
        let clock = self.clock.locked();
        let now = match clock.as_ref().and_then(|clock| clock(Duration::ZERO)) {
            Some(when) => Stamp::Dated(when),
            None => Stamp::Undated(Instant::now()),
        };
        change(now)
    }

    /// Take `clock` as the device's, and date with it every event still
    /// waiting for a date, each from its age. `each` visits every stamp
    /// kept, under the records' own lock, and is called twice: the clock is
    /// asked between the two, with the records unlocked. An event the clock
    /// has no date for goes on waiting, for a clock lent later.
    pub(crate) fn lend(&self, clock: ScPortClock, each: impl Fn(&mut dyn FnMut(&mut Stamp))) {
        let mut held = self.clock.locked();
        let mut dates: HashMap<Instant, Option<(Date, Time)>> = HashMap::new();
        each(&mut |stamp| {
            if let Stamp::Undated(at) = *stamp {
                dates.insert(at, None);
            }
        });
        let now = Instant::now();
        for (at, date) in &mut dates {
            *date = clock(now.saturating_duration_since(*at));
        }
        each(&mut |stamp| {
            if let Stamp::Undated(at) = *stamp
                && let Some(Some(when)) = dates.get(&at)
            {
                *stamp = Stamp::Dated(*when);
            }
        });
        *held = Some(clock);
    }
}
