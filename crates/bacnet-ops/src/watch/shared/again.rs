//! A read of a watched point asked for by
//! [`WatchControl::read_again`](super::super::WatchControl::read_again)
//! (#3232).
//!
//! Each call takes a number, the hub's next, and leaves it on the entries of
//! its points. A scheduler's job notes the number of the last call as its
//! first request goes ([`Job`](super::super::device)): its reads are newer
//! than that call and all before it, and so serve them. Numbers say so and
//! not instants, as a call and a request may share one.
//!
//! The number is on the entry and not in the device's inbox, so that it goes
//! along with a point that is handed to another scheduler.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{Registry, Shared};

impl Shared {
    /// The last call that asked for a read of the point; 0 while none has.
    pub(in crate::watch) fn asked_again(&self) -> u64 {
        self.again.load(Ordering::Relaxed)
    }
}

impl Registry {
    /// The number of the last call; 0 before the first.
    pub(in crate::watch) fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }

    /// Have each of `points` read again by its device's scheduler.
    pub(in crate::watch) fn read_again(&self, points: &[Arc<Shared>]) {
        let call = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
        for point in points {
            point.again.fetch_max(call, Ordering::Relaxed);
        }
        // Marked before the lock is taken: whichever scheduler has a point
        // under it is woken after that, and one that gets the point later
        // finds the mark.
        let table = self.table();
        for point in points {
            if let Some(device) = table.slot_of(point) {
                device.wake.notify_one();
            }
        }
    }
}
