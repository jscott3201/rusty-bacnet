//! How often a hub's schedulers go round their loops (#3188).

use std::sync::atomic::{AtomicUsize, Ordering};

/// The turns so far, and, once above zero, the most there may be: the next
/// panics the scheduler. One that turns without end keeps the paused clock
/// from moving, so a test's bounded waits never fire; this stops it, and
/// they do.
#[derive(Debug, Default)]
pub(in crate::watch) struct Turns {
    count: AtomicUsize,
    most: AtomicUsize,
}

impl Turns {
    pub(in crate::watch) fn count(&self) {
        let count = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        let most = self.most.load(Ordering::Relaxed);
        assert!(
            most == 0 || count <= most,
            "{most} turns: the scheduler turns without end"
        );
    }

    pub(in crate::watch) fn so_far(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    pub(in crate::watch) fn stop_after(&self, most: usize) {
        self.most.store(most, Ordering::Relaxed);
    }
}
