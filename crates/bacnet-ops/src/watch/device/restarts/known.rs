//! The times of its last restart that a device gave, one after another, and
//! what each of them says (#3233).
//!
//! Each is compared with the one before. So a time that drifts slowly, as a
//! device takes how long it runs from its clock, tells of no restart. One that
//! a device works out anew for each answer would tell of a restart with each,
//! so changes in a row are counted:
//!
//! | The reading | It says |
//! |---|---|
//! | agrees with the one before | nothing. If it agrees with that of the last change too, [`STANDS`] or more after that, the time stands, and the row ends |
//! | is another, up to the fourth in a row | that the device restarted |
//! | is another, the fifth in a row | nothing: the time **moves by itself** |
//! | any after that | nothing, until one agrees with the one before, [`STANDS`] or more after that: the time stands |
//!
//! While it moves by itself, the time is left out of the polls and read once
//! an hour ([`asked`](super::asked)).

use std::time::Duration;

use tokio::time::Instant;

use super::Reading;

/// The change in a row that says that the time moves by itself.
const MOVES: u8 = 5;

/// How long after another a reading that agrees with it says that the time
/// stands. Polls that follow closer would find that of a clock.
const STANDS: Duration = Duration::from_secs(10);

/// What a reading says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Says {
    /// The device runs since the last one.
    Same,
    /// It restarted.
    Restarted,
    /// Nothing: the time moves by itself.
    Nothing,
}

/// What is known of the time that one device gives.
#[derive(Debug, Clone)]
pub(in crate::watch) struct Known {
    /// The last reading.
    last: Reading,
    /// When that was taken.
    read: Instant,
    /// The changes in a row, up to [`MOVES`].
    changes: u8,
    /// What a reading has to agree with for the time to stand: that of the
    /// last change, or the last one since the time moves by itself.
    stands: Option<(Instant, Reading)>,
}

impl Known {
    /// The first reading, taken at `read`.
    pub(super) fn first(read: Instant, last: Reading) -> Self {
        Self {
            last,
            read,
            changes: 0,
            stands: None,
        }
    }

    /// Whether the time moves by itself.
    pub(super) fn moves(&self) -> bool {
        self.changes == MOVES
    }

    /// What `reading`, taken at `now`, says.
    pub(super) fn takes(&mut self, now: Instant, reading: Reading) -> Says {
        let moved = self.moves();
        let changed = !moved && !self.last.agrees(&reading);
        (self.last, self.read) = (reading, now);
        if changed {
            self.changes += 1;
            // What says that the time moves isn't one of the two that agree.
            self.stands = (!self.moves()).then(|| (now, self.last.clone()));
            return match self.moves() {
                true => Says::Nothing,
                false => Says::Restarted,
            };
        }
        let stands = |(at, before): &(Instant, Reading)| {
            now.saturating_duration_since(*at) >= STANDS && before.agrees(&self.last)
        };
        if self.stands.as_ref().is_some_and(stands) {
            (self.changes, self.stands) = (0, None);
        } else if moved {
            self.stands = Some((now, self.last.clone()));
            return Says::Nothing;
        }
        Says::Same
    }

    /// Whether the last reading was taken after that of `other`.
    pub(super) fn is_newer(&self, other: &Self) -> bool {
        self.read > other.read
    }

    /// The last reading, if the device restarted since it gave `before`, as
    /// far as these say.
    pub(super) fn since(&self, before: &Self) -> Option<&Reading> {
        let stand = !self.moves() && !before.moves();
        (stand && !self.last.agrees(&before.last)).then_some(&self.last)
    }
}

#[cfg(test)]
mod tests;
