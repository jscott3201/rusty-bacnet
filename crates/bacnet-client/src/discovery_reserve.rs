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
    /// When an answer was last dropped for want of a row.
    dropped: Option<Instant>,
}

impl Lookup {
    fn is_open(&self, now: Instant) -> bool {
        now.checked_duration_since(self.asked)
            .is_none_or(|since| since < NOTED_FOR)
    }
}

/// The instances this client asked for lately, by the [module's
/// rules](self). One whose time is over stays until its room is needed.
#[derive(Debug, Default)]
pub(super) struct Lookups(BTreeMap<u32, Lookup>);

impl Lookups {
    /// Note `instance`, unless [`MAX_LOOKUPS`] others are.
    fn note(&mut self, instance: u32, now: Instant) {
        if let Some(lookup) = self.0.get_mut(&instance) {
            lookup.asked = now;
            lookup.took = 0;
            return;
        }
        if self.0.len() >= MAX_LOOKUPS {
            self.0.retain(|_, lookup| lookup.is_open(now));
        }
        if self.0.len() < MAX_LOOKUPS {
            let lookup = Lookup {
                asked: now,
                took: 0,
                dropped: None,
            };
            self.0.insert(instance, lookup);
        }
    }

    /// Whether an I-Am for `instance` from a new address may take a row of
    /// the reserve while the table holds `rows`: counted when it may, and
    /// remembered as dropped when its lookup is open and it may not.
    pub(super) fn take(&mut self, instance: u32, rows: usize, now: Instant) -> bool {
        let Some(lookup) = self.0.get_mut(&instance).filter(|l| l.is_open(now)) else {
            return false;
        };
        if rows >= MAX_ROWS || lookup.took >= ROWS_PER_LOOKUP {
            lookup.dropped = Some(now);
            return false;
        }
        lookup.took += 1;
        true
    }

    /// Whether an answer for `instance` had, or has, a row of the reserve
    /// to take: its lookup is open and dropped none at `since` or later.
    fn has_room(&self, instance: u32, since: Instant, now: Instant) -> bool {
        self.0.get(&instance).is_some_and(|lookup| {
            lookup.is_open(now) && lookup.dropped.is_none_or(|dropped| dropped < since)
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
    /// `since` or later, may have been dropped for want of a row: the
    /// ordinary rows are taken ([`is_full`](Self::is_full)), and the
    /// reserve is too, or the instance isn't noted, or one of its answers
    /// was dropped since.
    pub(crate) fn is_full_for(&self, instance: u32, since: Instant) -> bool {
        self.is_full()
            && (self.rows.len() >= MAX_ROWS || !self.lookups.has_room(instance, since, now()))
    }
}

#[cfg(test)]
#[path = "discovery_reserve_tests.rs"]
mod tests;
