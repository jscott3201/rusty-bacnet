//! Room in a full discovery table for the devices this client asked for
//! (#2833).
//!
//! Any station can fill the table with I-Ams nobody asked for. Above the
//! [`MAX_DEVICE_TABLE_ENTRIES`] rows open to every I-Am the table therefore
//! keeps [`RESERVED_ROWS`] more, which only an answer to a lookup may take:
//! an I-Am for an instance this client itself asked for, alone, in a Who-Is.
//!
//! # The rules
//!
//! - **Who may take a row.** An I-Am from a new address takes one while the
//!   table holds fewer than 4,096. From there up to 5,120 it takes one only
//!   when its instance is noted. A registration by hand is no answer, so it
//!   never takes one there. An address with a row is refreshed as ever.
//! - **What notes an instance.** A Who-Is of this client's whose limits
//!   both name it, however it is sent. One for a range of instances, or for
//!   every device, notes nothing: with 4,096 rows held it finds no new
//!   device.
//! - **For how long.** [`NOTED_FOR`], from just before the frame is sent, as
//!   the answer can come at once. The client isn't told how long its caller
//!   waits. A note ends by its time alone: a send that failed leaves it, as
//!   the frame may have reached some stations all the same and another
//!   lookup may wait on the same note, and it costs no more than any other.
//! - **How many rows.** At most [`ROWS_PER_LOOKUP`] for each Who-Is, as
//!   several addresses may answer for one instance. Another Who-Is for the
//!   instance starts the time and that count again; an I-Am starts neither.
//! - **How many instances.** At most [`MAX_LOOKUPS`] at once. The Who-Is for
//!   one more goes out all the same, and its answers have no right to a
//!   reserved row.
//! - **Rows that go.** No row is marked as a reserved one, and none in use
//!   is evicted: the reserve is the room above 4,096 rows, not a set of
//!   them. When any row goes, a row a lookup took counts as an ordinary one
//!   from then on, and an I-Am nobody asked for takes none until fewer than
//!   4,096 are left. Every row ages alike.
//! - **What a lookup learns.** An answer the table dropped is remembered by
//!   its time with its instance's note, open or ended, and counts for every
//!   lookup sent before it, even once rows went. A lookup that had no note
//!   for some of its time, as there was none left, may have lost an answer
//!   nothing remembers, so while the table is full it is told so.
//! - **When an answer was dropped.** The first drop since the latest Who-Is
//!   for the instance is remembered beside the last one, so whether one fell
//!   in a window that began with that Who-Is is known exactly, however late
//!   it is asked. Another Who-Is starts the first again: a drop before it is
//!   then forgotten once another follows.
//!
//! # A hostile station
//!
//! It can answer every lookup from addresses it forges. That takes at most
//! four rows for each Who-Is the client sends, so the reserve fills no
//! faster than the client asks, and when it is full a new lookup fails as
//! it does with no reserve. It can't keep an instance noted, and it can't
//! put out a device the table holds. It can keep the rows it got by
//! announcing them again, as it can any row. Each claim a lookup finds may
//! be asked which device it is (`bacnet-ops`), the forged ones too, so a
//! lookup can cost more than one that ended at the full table, but no more
//! than in a table with room, where nothing limits how many addresses claim
//! one instance.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

use super::{DeviceTable, MAX_DEVICE_TABLE_ENTRIES, now};

/// The rows kept above [`MAX_DEVICE_TABLE_ENTRIES`] for answers to this
/// client's own lookups.
pub(super) const RESERVED_ROWS: usize = 1024;

/// The most rows the table holds, the reserve included.
pub(super) const MAX_ROWS: usize = MAX_DEVICE_TABLE_ENTRIES + RESERVED_ROWS;

/// The reserved rows the answers to one Who-Is may take. More than one, as
/// a second device claiming the instance must show; few, as a station can
/// forge any number of addresses.
pub(super) const ROWS_PER_LOOKUP: usize = 4;

/// The instances noted at once: what a full reserve holds at four rows
/// each.
pub(super) const MAX_LOOKUPS: usize = RESERVED_ROWS / ROWS_PER_LOOKUP;

/// How long after a Who-Is for one instance an I-Am for it counts as its
/// answer. Every caller in the workspace waits 3 s unless it is told
/// otherwise (`bacnet-ops`'s `RESOLVE_WAIT` and `DISCOVER_WAIT`, the CLI,
/// the write desk), and a caller may set any wait, so no fixed time covers
/// them all: this is ten times the usual one, for a slow trunk or a path
/// through several routers, and still leaves room for eight new instances
/// a second before [`MAX_LOOKUPS`] is reached.
pub(super) const NOTED_FOR: Duration = Duration::from_secs(30);

/// One instance this client asked for.
#[derive(Debug)]
struct Lookup {
    /// When the latest Who-Is for it was about to go out.
    asked: Instant,
    /// The reserved rows its answers took since then.
    took: usize,
    /// When an I-Am for it was last dropped for want of a row, the note
    /// open or ended.
    dropped: Option<Instant>,
    /// When one was first dropped since [`asked`](Self::asked).
    first_dropped: Option<Instant>,
    /// [`Lookups::forgot`] when this note was made: a lookup for the
    /// instance sent by then may have lost an answer before it.
    unsure: Option<Instant>,
}

impl Lookup {
    fn is_open(&self, now: Instant) -> bool {
        now.checked_duration_since(self.asked)
            .is_none_or(|since| since < NOTED_FOR)
    }
}

/// The instances this client asked for lately, by the [module's
/// rules](self).
#[derive(Debug, Default)]
pub(super) struct Lookups {
    /// Each noted instance. One whose time is over stays, and remembers the
    /// answers dropped after it, until its room is needed.
    noted: BTreeMap<u32, Lookup>,
    /// When the latest Who-Is went out for an instance that has no note any
    /// more, or got none: an answer to it dropped since isn't remembered as
    /// this instance's.
    forgot: Option<Instant>,
}

impl Lookups {
    /// Note `instance`, unless [`MAX_LOOKUPS`] others are.
    fn note(&mut self, instance: u32, now: Instant) {
        if let Some(lookup) = self.noted.get_mut(&instance) {
            lookup.asked = now;
            lookup.took = 0;
            lookup.first_dropped = None;
            return;
        }
        if self.noted.len() >= MAX_LOOKUPS {
            let forgot = &mut self.forgot;
            self.noted.retain(|_, lookup| {
                let open = lookup.is_open(now);
                if !open {
                    *forgot = (*forgot).max(Some(lookup.asked));
                }
                open
            });
        }
        if self.noted.len() >= MAX_LOOKUPS {
            self.forgot = Some(now);
            return;
        }
        let lookup = Lookup {
            asked: now,
            took: 0,
            dropped: None,
            first_dropped: None,
            unsure: self.forgot,
        };
        self.noted.insert(instance, lookup);
    }

    /// Whether an I-Am for `instance` from a new address may take a row of
    /// the reserve while the table holds `rows`: counted when it may, and
    /// remembered as dropped, if the instance has a note, when it may not.
    pub(super) fn take(&mut self, instance: u32, rows: usize, now: Instant) -> bool {
        let Some(lookup) = self.noted.get_mut(&instance) else {
            return false;
        };
        if !lookup.is_open(now) || rows >= MAX_ROWS || lookup.took >= ROWS_PER_LOOKUP {
            lookup.dropped = Some(now);
            lookup.first_dropped.get_or_insert(now);
            return false;
        }
        lookup.took += 1;
        true
    }

    /// Whether an I-Am for `instance` is known to have been dropped at
    /// `since` or later.
    fn dropped(&self, instance: u32, since: Instant) -> bool {
        let dropped = self.noted.get(&instance).and_then(|noted| noted.dropped);
        dropped.is_some_and(|dropped| dropped >= since)
    }

    /// Whether an I-Am for `instance` is known to have been dropped `within`
    /// a window: exactly, unless this client sent another Who-Is for the
    /// instance after the drop, and another was dropped since.
    fn dropped_within(&self, instance: u32, within: &RangeInclusive<Instant>) -> bool {
        self.noted.get(&instance).is_some_and(|lookup| {
            let known = [lookup.first_dropped, lookup.dropped];
            known.iter().flatten().any(|at| within.contains(at))
        })
    }

    /// Whether the reserve is open to the answers for `instance` now, and
    /// any dropped at `since` or later is remembered.
    fn covers(&self, instance: u32, since: Instant, now: Instant) -> bool {
        self.noted.get(&instance).is_some_and(|lookup| {
            lookup.is_open(now) && lookup.unsure.is_none_or(|unsure| unsure < since)
        })
    }
}

impl DeviceTable {
    /// This client is about to send a Who-Is for `instance` alone: its
    /// answers may take rows of the reserve ([module docs](self)).
    pub(crate) fn asked_for(&mut self, instance: u32) {
        self.lookups.note(instance, now());
    }

    /// Whether an answer to this client's Who-Is for `instance`, sent at
    /// `since` or later, was dropped for want of a row, however many rows
    /// went since, or may have been, or the next would be: the ordinary rows
    /// are taken
    /// ([`is_full`](Self::is_full)), and the reserve is too, or the
    /// instance isn't noted, or it wasn't for some of the time.
    pub(crate) fn is_full_for(&self, instance: u32, since: Instant) -> bool {
        self.lookups.dropped(instance, since)
            || self.is_full()
                && (self.rows.len() >= MAX_ROWS || !self.lookups.covers(instance, since, now()))
    }

    /// Whether an I-Am for `instance`, which this client asked for, is known
    /// to have been dropped for want of a row `within` a window.
    pub(crate) fn answer_dropped(&self, instance: u32, within: &RangeInclusive<Instant>) -> bool {
        self.lookups.dropped_within(instance, within)
    }
}

#[cfg(test)]
#[path = "discovery_reserve_tests.rs"]
mod tests;
