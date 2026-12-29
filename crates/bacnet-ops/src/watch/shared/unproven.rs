//! A point that names its device's instance with its address, where the device
//! answered and didn't say whether it is that one (#3234): the point is
//! unreachable as [`Why::Unconfirmed`], with the last value that was proven
//! and with its subscription, until a proof holds. Then it has the reason it
//! had before.
//!
//! And one whose device proved to be that one, though a notification named
//! another sender, and that is subscribed again.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use super::{EntryState, Shared, release};
use crate::DeviceAddress;
use crate::watch::Why;
use crate::watch::hub::{Phase, Source};
use crate::watch::sample::Via;

impl EntryState {
    /// The device proved to be the point's: the reason it had stands again,
    /// unless it was given another since.
    pub(super) fn proves(&mut self) {
        let unconfirmed = self.is_unconfirmed();
        if let Some(why) = self.unproven.take().filter(|_| unconfirmed) {
            self.snapshot.why = why;
        }
    }

    fn is_unconfirmed(&self) -> bool {
        self.snapshot.why == Some(Why::Unconfirmed)
    }
}

impl Shared {
    /// The device didn't say whether it is the point's, as `note` has it, for
    /// a point that is polled. `why` is the reason for that, if it is a new
    /// one.
    pub(in crate::watch) fn unconfirmed(&self, seq: &AtomicU64, why: Option<Why>, note: &str) {
        let mut entry = self.lock();
        if entry.ended() {
            return;
        }
        // The reason before that, if it is so already.
        entry.proves();
        let had = entry.snapshot.why.take();
        entry.unproven = Some(why.or(had));
        let snapshot = &mut entry.snapshot;
        snapshot.why = Some(Why::Unconfirmed);
        let same = (snapshot.state, snapshot.source) == (Phase::Unreachable, Some(Source::Poll));
        (snapshot.state, snapshot.source) = (Phase::Unreachable, Some(Source::Poll));
        let told = entry.own_note().replace(note.to_string());
        if !same || told.as_deref() != Some(note) {
            self.changed(&mut entry, seq, Duration::ZERO);
        }
        release(entry);
        self.sample(Err(note.to_string()), Via::Poll);
    }

    /// The note that the point at `at` has if it is polled because a
    /// notification named another sender.
    pub(in crate::watch) fn misnamed(&self, at: &DeviceAddress) -> Option<String> {
        let entry = self.lock();
        let had = entry.unproven.as_ref().filter(|_| entry.is_unconfirmed());
        let why = had.unwrap_or(&entry.snapshot.why).as_ref();
        why.filter(|why| matches!(why, Why::ForeignSender { .. }))?
            .note(at)
    }

    /// The point is subscribed, and shown so: no reason why it wasn't, and no
    /// error of a first read, stands any longer.
    pub(in crate::watch) fn subscribed(&self, seq: &AtomicU64) {
        {
            let mut entry = self.lock();
            entry.snapshot.why = None;
            entry.failure = None;
        }
        self.set_state(seq, Some(Source::Cov), Phase::Live, None);
    }
}
