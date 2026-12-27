//! When a device's polls are due (#3188).
//!
//! They are due at instants one `poll_every` apart, counted from the start
//! of a poll and not from its end, so the time a poll takes doesn't add to
//! the interval:
//!
//! - A poll that runs past an instant skips it, and the next goes at the
//!   first instant after its end. No two polls are out at once, and none
//!   follows another without a wait.
//! - A poll that starts late, the device's other work having held it up,
//!   has the instants counted from its own start, so the next is still an
//!   interval away. Up to one tick of the scheduler isn't late: the
//!   instants stay where they are, and don't drift by what a wake-up takes.
//! - A wait at the device's gate, or for a place at the client's rate, lies
//!   inside the poll, which started before it: it is time the poll takes,
//!   and no late start.
//! - The first poll after a silence starts the instants again, and so does
//!   the first after an instant with nothing to read. A polled point's
//!   first read stands in for a poll while there are no instants.

use std::time::Duration;

use tokio::time::Instant;

use super::TICK;

/// The instants a device's polls are due at.
#[derive(Debug, Default)]
pub(super) struct Schedule {
    /// The instant the next poll is due at, or the poll out was; `None`
    /// while there are none: a poll is due at once.
    due: Option<Instant>,
}

impl Schedule {
    /// Whether a poll is due at `now`.
    pub(super) fn is_due(&self, now: Instant) -> bool {
        self.due.is_none_or(|due| due <= now)
    }

    /// The instant after `now` the next poll is due at, for the scheduler to
    /// wake at; `None` when one is due already.
    pub(super) fn next(&self, now: Instant) -> Option<Instant> {
        self.due.filter(|due| *due > now)
    }

    /// Nothing was there to read at an instant: the next poll starts them
    /// again.
    pub(super) fn idle(&mut self) {
        self.due = None;
    }

    /// A poll that is due starts at `now`, the first since a silence if
    /// `anew`. Returns the instant it is for: the one it was due at, or its
    /// start when that is later by more than a tick.
    pub(super) fn started(&mut self, now: Instant, anew: bool) -> Instant {
        let in_time = |due: &Instant| now.saturating_duration_since(*due) <= TICK;
        let due = self.due.filter(|due| !anew && in_time(due)).unwrap_or(now);
        self.due = Some(due);
        due
    }

    /// The poll that started last ended at `now`; polls are `every` apart.
    pub(super) fn ended(&mut self, now: Instant, every: Duration) {
        let due = self.due.unwrap_or(now);
        self.due = Some(due + every * (passed(due, now, every) + 1));
    }

    /// A polled point's first read ended at `now`; polls are `every` apart.
    pub(super) fn read_first(&mut self, now: Instant, every: Duration) {
        self.due.get_or_insert(now + every);
    }
}

/// How many whole `every` lie between `from` and `to`.
fn passed(from: Instant, to: Instant, every: Duration) -> u32 {
    let whole = to.saturating_duration_since(from).as_nanos() / every.as_nanos().max(1);
    u32::try_from(whole).unwrap_or(u32::MAX - 1)
}

#[cfg(test)]
mod tests;
