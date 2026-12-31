//! A restart of a point's device, told to the point (#3233): noted before
//! what came of the same request is taken, so that one update has both, and
//! told by itself to a point that nothing else came for.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use super::{Shared, release};
use crate::watch::Restarted;

impl Shared {
    /// The point's device restarted, as `restarted` says but for its count,
    /// which is the point's own. The next change tells of it, or
    /// [`tell_restart`](Self::tell_restart). Nothing changes for a watch that
    /// has ended.
    pub(in crate::watch) fn restarted(&self, restarted: Restarted) {
        let mut entry = self.lock();
        if entry.ended() {
            return;
        }
        let before = entry.snapshot.restarted.as_ref();
        let count = before.map_or(1, |before| before.count + 1);
        entry.snapshot.restarted = Some(Restarted { count, ..restarted });
        entry.untold = true;
    }

    /// Signal the restart noted last, at once, unless a change told of it
    /// since.
    pub(in crate::watch) fn tell_restart(&self, seq: &AtomicU64) {
        let mut entry = self.lock();
        if entry.untold && !entry.ended() {
            self.changed(&mut entry, seq, Duration::ZERO);
        }
        release(entry);
    }
}
