//! Whose a point's values are: which instance its device is, whether an
//! answer named it, and whether the rows are of a device that gave no name.

use super::{EntryState, Shared, fold};
use crate::format::RawRow;

impl EntryState {
    /// The device at the point's address answered with `read`: that goes into
    /// the rows.
    pub(super) fn answered(&mut self, read: &[RawRow]) {
        self.valued();
        fold(&mut self.snapshot.rows, read);
    }

    /// The rows have a value of the device at the point's address.
    pub(super) fn valued(&mut self) {
        self.doubtful |= !self.confirmed;
    }

    /// None of the values is the point's.
    pub(super) fn drop_rows(&mut self) {
        (self.failure, self.doubtful) = (None, false);
        self.snapshot.rows.clear();
    }

    /// Nor are they if a device that gave no name gave any of them: that may
    /// have been another.
    pub(super) fn drop_doubtful(&mut self) {
        if self.doubtful {
            self.drop_rows();
        }
    }

    /// The device at the point's address named itself its own: what was read
    /// there before is the point's too.
    fn confirm(&mut self) {
        (self.confirmed, self.doubtful) = (true, false);
    }
}

impl Shared {
    /// The instance of the point's device: `found` when none was known, or
    /// when the device itself named `found` (`confirmed`, an answer to a
    /// request) and nothing it answered named the point's device before. A
    /// following point's own instance is never replaced.
    pub(in crate::watch) fn learn(&self, found: Option<u32>, confirmed: bool) -> Option<u32> {
        let mut entry = self.lock();
        let take = match (entry.identity, found) {
            (_, None) => false,
            // Its own instance: the device's word confirms it, and no other
            // replaces it.
            (Some(own), Some(found)) if entry.fixed => {
                if confirmed && own == found {
                    entry.confirm();
                }
                false
            }
            (None, Some(_)) => true,
            (Some(_), Some(_)) => confirmed && !entry.confirmed,
        };
        if take {
            entry.identity = found;
            if confirmed {
                entry.confirm();
            }
        }
        entry.identity
    }

    /// The instance of the point's device, if known.
    pub(in crate::watch) fn identity(&self) -> Option<u32> {
        self.lock().identity
    }

    /// The point's device, when the device itself named it in an answer.
    pub(in crate::watch) fn confirmed(&self) -> Option<u32> {
        let entry = self.lock();
        entry.identity.filter(|_| entry.confirmed)
    }

    /// The device at the address named itself `found`: the point's device
    /// from now on unless the device itself had named another for it, or
    /// the point follows another, which is returned (another device is
    /// there now).
    pub(in crate::watch) fn named(&self, found: u32, confirm: bool) -> Option<u32> {
        let mut entry = self.lock();
        match entry.identity {
            Some(own) if own != found && (entry.confirmed || entry.fixed) => Some(own),
            own => {
                if own != Some(found) {
                    entry.confirmed = false;
                }
                entry.identity = Some(found);
                if confirm {
                    entry.confirm();
                }
                None
            }
        }
    }
}
